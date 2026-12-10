use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Utc};

use crate::backups::{Backup, ObjectLocation, Retention};

const BASE_BACKUPS: &str = "base";
const WAL_FILES: &str = "wals";
const BASE_BACKUP_INFO: &str = "backup.info";
const SEGMENT_NAME_LENGTH: usize = 24;
const TIMELINE_LENGTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WalSegment(String);

impl WalSegment {
    pub fn parse(file_name: &str) -> Option<Self> {
        let name = file_name.get(..SEGMENT_NAME_LENGTH)?;
        let suffix = &file_name[SEGMENT_NAME_LENGTH..];
        let is_a_segment = name.bytes().all(|byte| byte.is_ascii_hexdigit())
            && (suffix.is_empty() || suffix.starts_with('.'));

        is_a_segment.then(|| Self(name.to_ascii_uppercase()))
    }

    pub fn timeline(&self) -> &str {
        &self.0[..TIMELINE_LENGTH]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseBackupInfo {
    pub begin_wal: WalSegment,
    pub end_time: DateTime<Utc>,
}

impl BaseBackupInfo {
    pub fn parse(text: &str) -> Option<Self> {
        let field = |name: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
                .map(str::trim)
        };

        let begin_wal = field("begin_wal")?;
        let end_time = field("end_time")?.replacen(' ', "T", 1);

        Some(Self {
            begin_wal: WalSegment::parse(begin_wal)
                .filter(|_| begin_wal.len() == SEGMENT_NAME_LENGTH)?,
            end_time: DateTime::parse_from_rfc3339(&end_time).ok()?.to_utc(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionVerdict {
    pub oldest_kept_started_at: DateTime<Utc>,
    pub kept: usize,
    pub expired: Vec<Backup>,
}

impl RetentionVerdict {
    pub fn of(retention: &Retention, backups: &[Backup], now: DateTime<Utc>) -> Option<Self> {
        let expired: Vec<Backup> = retention
            .expired(backups, now)
            .into_iter()
            .cloned()
            .collect();
        let oldest_kept_started_at = backups
            .iter()
            .filter(|backup| !expired.iter().any(|gone| gone.id == backup.id))
            .map(|backup| backup.started_at)
            .min()?;

        Some(Self {
            oldest_kept_started_at,
            kept: backups.len() - expired.len(),
            expired,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpiredBaseBackup {
    pub files: Vec<ObjectLocation>,
    pub info: ObjectLocation,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArchiveSweep {
    pub base_backups: Vec<ExpiredBaseBackup>,
    pub wal_files: Vec<ObjectLocation>,
}

#[derive(Debug, Default)]
struct BaseBackupFiles {
    info: Option<ObjectLocation>,
    files: Vec<ObjectLocation>,
}

#[derive(Debug, Default)]
struct ServerArchive {
    base_backups: BTreeMap<String, BaseBackupFiles>,
    wal_files: Vec<(WalSegment, ObjectLocation)>,
}

struct ReadableBaseBackup<'a> {
    server: &'a str,
    backup_id: &'a str,
    files: &'a BaseBackupFiles,
    info_at: &'a ObjectLocation,
    info: &'a BaseBackupInfo,
}

#[derive(Debug, Default)]
pub struct ArchiveInventory {
    servers: BTreeMap<String, ServerArchive>,
}

impl ArchiveInventory {
    pub fn of(objects: Vec<ObjectLocation>) -> Self {
        let mut inventory = Self::default();

        for object in objects {
            let key = object.key().as_str().to_string();
            let segments: Vec<&str> = key.split('/').collect();

            match segments.as_slice() {
                [server, BASE_BACKUPS, backup_id, file @ ..] if !file.is_empty() => {
                    let base_backup = inventory
                        .servers
                        .entry(server.to_string())
                        .or_default()
                        .base_backups
                        .entry(backup_id.to_string())
                        .or_default();

                    if file == [BASE_BACKUP_INFO] {
                        base_backup.info = Some(object);
                    } else {
                        base_backup.files.push(object);
                    }
                }
                [server, WAL_FILES, _, file_name] => {
                    if let Some(segment) = WalSegment::parse(file_name) {
                        inventory
                            .servers
                            .entry(server.to_string())
                            .or_default()
                            .wal_files
                            .push((segment, object));
                    }
                }
                _ => {}
            }
        }

        inventory
    }

    pub fn base_backup_infos(&self) -> impl Iterator<Item = &ObjectLocation> {
        self.servers
            .values()
            .flat_map(|server| server.base_backups.values())
            .filter_map(|base_backup| base_backup.info.as_ref())
    }

    pub fn plan(
        &self,
        infos: &HashMap<ObjectLocation, BaseBackupInfo>,
        retention: &RetentionVerdict,
    ) -> ArchiveSweep {
        let readable = self.readable_base_backups(infos);
        let newest_kept = newest_backup_ids(&readable, retention.kept);
        let is_expired = |base_backup: &ReadableBaseBackup<'_>| {
            base_backup.info.end_time < retention.oldest_kept_started_at
                && !newest_kept.contains(&(base_backup.server, base_backup.backup_id))
        };

        let mut sweep = ArchiveSweep::default();
        for (server, archive) in &self.servers {
            let (expired, remaining): (Vec<_>, Vec<_>) = readable
                .iter()
                .filter(|base_backup| base_backup.server == server.as_str())
                .partition(|base_backup| is_expired(base_backup));

            sweep
                .base_backups
                .extend(expired.iter().map(|base_backup| ExpiredBaseBackup {
                    files: base_backup.files.files.clone(),
                    info: base_backup.info_at.clone(),
                }));

            let Some(oldest_remaining) = remaining
                .iter()
                .min_by_key(|base_backup| base_backup.backup_id)
            else {
                continue;
            };
            let recovery_starts_at = &oldest_remaining.info.begin_wal;
            let other_timelines: BTreeSet<&str> = remaining
                .iter()
                .map(|base_backup| base_backup.info.begin_wal.timeline())
                .filter(|timeline| *timeline != recovery_starts_at.timeline())
                .collect();

            sweep.wal_files.extend(
                archive
                    .wal_files
                    .iter()
                    .filter(|(segment, _)| {
                        if segment.timeline() == recovery_starts_at.timeline() {
                            segment < recovery_starts_at
                        } else {
                            segment.timeline() < recovery_starts_at.timeline()
                                && !other_timelines.contains(segment.timeline())
                        }
                    })
                    .map(|(_, at)| at.clone()),
            );
        }

        sweep
    }

    fn readable_base_backups<'a>(
        &'a self,
        infos: &'a HashMap<ObjectLocation, BaseBackupInfo>,
    ) -> Vec<ReadableBaseBackup<'a>> {
        self.servers
            .iter()
            .flat_map(|(server, archive)| {
                archive
                    .base_backups
                    .iter()
                    .filter_map(move |(backup_id, files)| {
                        let info_at = files.info.as_ref()?;

                        Some(ReadableBaseBackup {
                            server,
                            backup_id,
                            files,
                            info_at,
                            info: infos.get(info_at)?,
                        })
                    })
            })
            .collect()
    }
}

fn newest_backup_ids<'a>(
    readable: &[ReadableBaseBackup<'a>],
    count: usize,
) -> BTreeSet<(&'a str, &'a str)> {
    let mut newest_first: Vec<(&str, &str)> = readable
        .iter()
        .map(|base_backup| (base_backup.server, base_backup.backup_id))
        .collect();
    newest_first.sort_by(|left, right| right.1.cmp(left.1));

    newest_first.into_iter().take(count).collect()
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use chrono::{Duration, TimeZone};
    use proptest::prelude::*;
    use uuid::Uuid;

    use super::*;
    use crate::{
        backups::{ArchivePrefix, BackupId, BackupMethod, backup::fixtures},
        deployments::DeploymentId,
        organisation::OrganisationId,
    };

    const SERVER: &str = "deployment-abc-db";

    fn prefix() -> ArchivePrefix {
        ArchivePrefix::new(
            OrganisationId(Uuid::from_u128(1)),
            DeploymentId(Uuid::from_u128(2)),
        )
    }

    fn at(key: &str) -> ObjectLocation {
        prefix().object(key).unwrap()
    }

    fn day(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, day, 1, 30, 0).unwrap()
    }

    fn segment(timeline: u32, number: u32) -> String {
        format!("{timeline:08X}00000000{number:08X}")
    }

    fn info(begin_wal: &str, end_time: DateTime<Utc>) -> BaseBackupInfo {
        BaseBackupInfo {
            begin_wal: WalSegment::parse(begin_wal).unwrap(),
            end_time,
        }
    }

    fn verdict(oldest_kept_started_at: DateTime<Utc>, kept: usize) -> RetentionVerdict {
        RetentionVerdict {
            oldest_kept_started_at,
            kept,
            expired: Vec::new(),
        }
    }

    fn keys(objects: &[ObjectLocation]) -> Vec<String> {
        let mut keys: Vec<String> = objects
            .iter()
            .map(|object| object.key().as_str().to_string())
            .collect();
        keys.sort();
        keys
    }

    struct Archive {
        objects: Vec<ObjectLocation>,
        infos: HashMap<ObjectLocation, BaseBackupInfo>,
    }

    impl Archive {
        fn new() -> Self {
            Self {
                objects: vec![at("autharie/nightly.json")],
                infos: HashMap::new(),
            }
        }

        fn base_backup(mut self, server: &str, day_taken: u32, timeline: u32, begin: u32) -> Self {
            let id = format!("202609{day_taken:02}T013000");
            let info_at = at(&format!("{server}/base/{id}/backup.info"));

            self.objects
                .push(at(&format!("{server}/base/{id}/data.tar.gz")));
            self.objects.push(info_at.clone());
            self.infos.insert(
                info_at,
                info(
                    &segment(timeline, begin),
                    day(day_taken) + Duration::minutes(4),
                ),
            );
            self
        }

        fn unreadable_base_backup(mut self, server: &str, day_taken: u32) -> Self {
            let id = format!("202609{day_taken:02}T013000");
            self.objects
                .push(at(&format!("{server}/base/{id}/data.tar.gz")));
            self.objects
                .push(at(&format!("{server}/base/{id}/backup.info")));
            self
        }

        fn wal(mut self, server: &str, file_name: &str) -> Self {
            let directory = &file_name[..16.min(file_name.len())];
            self.objects
                .push(at(&format!("{server}/wals/{directory}/{file_name}")));
            self
        }

        fn wals(self, server: &str, timeline: u32, numbers: std::ops::Range<u32>) -> Self {
            numbers.fold(self, |archive, number| {
                archive.wal(server, &format!("{}.gz", segment(timeline, number)))
            })
        }

        fn plan(&self, retention: &RetentionVerdict) -> ArchiveSweep {
            ArchiveInventory::of(self.objects.clone()).plan(&self.infos, retention)
        }
    }

    fn removed_base_backups(sweep: &ArchiveSweep) -> Vec<String> {
        let mut removed: Vec<String> = sweep
            .base_backups
            .iter()
            .map(|base_backup| base_backup.info.key().as_str().to_string())
            .collect();
        removed.sort();
        removed
    }

    #[test]
    fn a_segment_is_read_whatever_its_compression() {
        let plain = WalSegment::parse("000000010000000A000000FE").unwrap();

        assert_eq!(
            WalSegment::parse("000000010000000A000000FE.gz"),
            Some(plain.clone())
        );
        assert_eq!(
            WalSegment::parse("000000010000000a000000fe.partial"),
            Some(plain.clone())
        );
        assert_eq!(plain.timeline(), "00000001");
    }

    #[test]
    fn a_history_file_is_not_a_segment() {
        assert_eq!(WalSegment::parse("00000002.history"), None);
        assert_eq!(WalSegment::parse("00000002.history.gz"), None);
        assert_eq!(WalSegment::parse("000000010000000A000000FEX"), None);
        assert_eq!(WalSegment::parse("00000001000000ZZ000000FE"), None);
    }

    #[test]
    fn the_info_barman_writes_is_read() {
        let text = "backup_label=None\nbegin_offset=40\nbegin_time=2026-09-13 01:35:34.026490+00:00\nbegin_wal=000000010000000000000007\nend_time=2026-09-13 01:39:02.511803+00:00\nend_wal=000000010000000000000007\nstatus=DONE\ntimeline=1\n";

        assert_eq!(
            BaseBackupInfo::parse(text),
            Some(BaseBackupInfo {
                begin_wal: WalSegment::parse("000000010000000000000007").unwrap(),
                end_time: Utc.with_ymd_and_hms(2026, 9, 13, 1, 39, 2).unwrap()
                    + Duration::microseconds(511_803),
            })
        );
    }

    #[test]
    fn an_info_in_another_zone_or_without_fraction_is_read_as_the_same_instant() {
        let text = "begin_wal=000000010000000000000007\nend_time=2026-09-13 03:39:02+02:00\n";

        assert_eq!(
            BaseBackupInfo::parse(text).map(|info| info.end_time),
            Some(Utc.with_ymd_and_hms(2026, 9, 13, 1, 39, 2).unwrap())
        );
    }

    #[test]
    fn an_info_of_a_backup_that_did_not_finish_is_not_read() {
        assert_eq!(
            BaseBackupInfo::parse("begin_wal=None\nend_time=None\nstatus=FAILED\n"),
            None
        );
        assert_eq!(
            BaseBackupInfo::parse("begin_wal=000000010000000000000007\nstatus=STARTED\n"),
            None
        );
        assert_eq!(BaseBackupInfo::parse(""), None);
    }

    #[test]
    fn base_backups_older_than_the_oldest_kept_archive_are_removed_with_their_files() {
        let archive = Archive::new()
            .base_backup(SERVER, 1, 1, 3)
            .base_backup(SERVER, 2, 1, 6)
            .base_backup(SERVER, 3, 1, 9);

        let sweep = archive.plan(&verdict(day(2), 2));

        assert_eq!(
            removed_base_backups(&sweep),
            vec![format!("{SERVER}/base/20260901T013000/backup.info")]
        );
        assert_eq!(
            keys(&sweep.base_backups[0].files),
            vec![format!("{SERVER}/base/20260901T013000/data.tar.gz")]
        );
    }

    #[test]
    fn segments_before_the_oldest_remaining_base_backup_are_removed() {
        let archive = Archive::new()
            .base_backup(SERVER, 1, 1, 3)
            .base_backup(SERVER, 2, 1, 6)
            .wals(SERVER, 1, 1..9)
            .wal(SERVER, "00000001.history")
            .wal(SERVER, &format!("{}.00000028.backup", segment(1, 6)));

        let sweep = archive.plan(&verdict(day(2), 1));

        assert_eq!(
            keys(&sweep.wal_files),
            (1..6)
                .map(|number| format!("{SERVER}/wals/0000000100000000/{}.gz", segment(1, number)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn nothing_is_removed_while_every_archive_is_kept() {
        let archive = Archive::new()
            .base_backup(SERVER, 1, 1, 3)
            .base_backup(SERVER, 2, 1, 6)
            .wals(SERVER, 1, 3..9);

        assert_eq!(archive.plan(&verdict(day(1), 2)), ArchiveSweep::default());
    }

    #[test]
    fn a_base_backup_whose_info_cannot_be_read_is_left_alone() {
        let archive = Archive::new()
            .unreadable_base_backup(SERVER, 1)
            .base_backup(SERVER, 2, 1, 6)
            .base_backup(SERVER, 3, 1, 9)
            .wals(SERVER, 1, 1..12);

        let sweep = archive.plan(&verdict(day(3), 1));

        assert_eq!(
            removed_base_backups(&sweep),
            vec![format!("{SERVER}/base/20260902T013000/backup.info")]
        );
        assert_eq!(sweep.wal_files.len(), 8);
    }

    #[test]
    fn the_newest_base_backups_are_kept_even_when_their_times_say_expired() {
        let archive = Archive::new()
            .base_backup(SERVER, 1, 1, 3)
            .base_backup(SERVER, 2, 1, 6)
            .base_backup(SERVER, 3, 1, 9);

        let sweep = archive.plan(&verdict(day(20), 2));

        assert_eq!(
            removed_base_backups(&sweep),
            vec![format!("{SERVER}/base/20260901T013000/backup.info")]
        );
    }

    #[test]
    fn a_server_left_without_a_base_backup_keeps_its_segments() {
        let archive = Archive::new()
            .base_backup("old-db", 1, 1, 3)
            .wals("old-db", 1, 1..5)
            .base_backup(SERVER, 5, 1, 3)
            .wals(SERVER, 1, 1..5);

        let sweep = archive.plan(&verdict(day(5), 1));

        assert_eq!(
            removed_base_backups(&sweep),
            vec!["old-db/base/20260901T013000/backup.info".to_string()]
        );
        assert_eq!(
            keys(&sweep.wal_files),
            (1..3)
                .map(|number| format!("{SERVER}/wals/0000000100000000/{}.gz", segment(1, number)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn segments_of_an_earlier_timeline_go_unless_a_remaining_base_backup_starts_on_it() {
        let promoted = Archive::new()
            .base_backup(SERVER, 1, 1, 3)
            .base_backup(SERVER, 2, 2, 9)
            .wals(SERVER, 1, 1..8)
            .wals(SERVER, 2, 8..12)
            .wal(SERVER, "00000002.history");

        let sweep = promoted.plan(&verdict(day(2), 1));

        assert_eq!(sweep.wal_files.len(), 7 + 1);

        let later_timeline_kept = Archive::new()
            .base_backup(SERVER, 1, 1, 3)
            .base_backup(SERVER, 2, 2, 9)
            .wals(SERVER, 1, 1..8)
            .wals(SERVER, 2, 8..12);

        let sweep = later_timeline_kept.plan(&verdict(day(1), 2));

        assert_eq!(
            keys(&sweep.wal_files),
            (1..3)
                .map(|number| format!("{SERVER}/wals/0000000100000000/{}.gz", segment(1, number)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn the_verdict_names_what_expired_and_where_the_kept_archives_start() {
        let taken = |id: u128, day_taken: u32| {
            let mut backup = fixtures::backup(BackupMethod::Physical, "26.0.0", 17);
            backup.id = BackupId(Uuid::from_u128(id));
            backup.started_at = day(day_taken);
            backup.finished_at = day(day_taken) + Duration::minutes(4);
            backup
        };
        let backups = vec![taken(1, 1), taken(2, 2), taken(3, 3), taken(4, 4)];
        let retention = Retention::new(NonZeroU32::new(2).unwrap(), 0).unwrap();

        let verdict = RetentionVerdict::of(&retention, &backups, day(10)).unwrap();

        assert_eq!(verdict.kept, 2);
        assert_eq!(verdict.oldest_kept_started_at, day(3));
        assert_eq!(
            verdict
                .expired
                .iter()
                .map(|backup| backup.id.0.as_u128())
                .collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert_eq!(RetentionVerdict::of(&retention, &[], day(10)), None);
    }

    proptest! {
        #[test]
        fn a_plan_never_takes_what_a_kept_archive_needs(
            begins in proptest::collection::btree_set(1u32..400, 1..8),
            kept in 1usize..8,
            segments in proptest::collection::btree_set(0u32..420, 0..80),
        ) {
            let begins: Vec<u32> = begins.into_iter().collect();
            let kept = kept.min(begins.len());
            let first_kept = begins.len() - kept;

            let archive = begins
                .iter()
                .enumerate()
                .fold(Archive::new(), |archive, (taken, begin)| {
                    archive.base_backup(SERVER, taken as u32 + 1, 1, *begin)
                });
            let archive = segments
                .iter()
                .fold(archive, |archive, number| archive.wal(SERVER, &segment(1, *number)));

            let sweep = archive.plan(&verdict(day(first_kept as u32 + 1), kept));

            let removed = removed_base_backups(&sweep);
            prop_assert_eq!(removed.len(), first_kept);
            for taken in first_kept..begins.len() {
                let kept_info = format!("{SERVER}/base/202609{:02}T013000/backup.info", taken + 1);
                prop_assert!(!removed.contains(&kept_info));
            }

            let recovery_starts_at = segment(1, begins[first_kept]);
            for removed_segment in keys(&sweep.wal_files) {
                let name = removed_segment.rsplit('/').next().unwrap().to_string();
                prop_assert!(name < recovery_starts_at);
            }
            let removable = segments.iter().filter(|number| **number < begins[first_kept]).count();
            prop_assert_eq!(sweep.wal_files.len(), removable);
        }
    }
}
