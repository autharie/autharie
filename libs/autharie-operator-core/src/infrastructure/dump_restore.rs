use autharie_crds::v1alpha::identity_instance::{
    BackupConfig, DatabaseMode, DumpRestorePhase, IdentityInstance,
};
use chrono::{DateTime, Utc};
use k8s_openapi::api::batch::v1::Job;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::OperatorError;
use crate::infrastructure::archive::split_destination;
use crate::infrastructure::dumps::{
    DUMP_FILE, UPLOAD_IMAGE, deployment_id, encryption_of, pod_security_context, pod_volumes,
    postgres_env, prefix, security_context, store_env,
};

const RESTORE_SQL_FILE: &str = "/dump/restore.sql";
const START_WINDOW_MINUTES: i64 = 30;
const MAX_JOB_NAME: usize = 63;
const DUMP_SUFFIX: &str = ".dump";
const ID_CHARS_IN_NAME: usize = 8;
const DEADLINE_SECONDS: i64 = 1800;
const KEEP_FINISHED_SECONDS: i64 = 86_400;

pub const NOT_A_DUMP_OF_THIS_DEPLOYMENT: &str = "not a dump of this deployment";
pub const EXPIRED_BEFORE_START: &str = "the request expired before the restore could start";

pub struct RestoreTarget<'a> {
    pub instance_name: &'a str,
    pub namespace: &'a str,
    pub database_secret: &'a str,
    pub backup: &'a BackupConfig,
    pub region: &'a str,
    pub postgres_image: &'a str,
    pub id: &'a str,
    pub key: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreJobState {
    Running,
    Succeeded,
    Failed,
}

pub fn restore_in_progress(instance: &IdentityInstance) -> bool {
    if instance.spec.database.mode != DatabaseMode::Shared {
        return false;
    }
    let Some(request) = instance.spec.dump_restore.as_ref() else {
        return false;
    };
    match instance
        .status
        .as_ref()
        .and_then(|status| status.dump_restore.as_ref())
    {
        Some(status) if status.id == request.id => status.phase == DumpRestorePhase::Running,
        _ => true,
    }
}

pub fn key_belongs_to(deployment: Uuid, key: &str) -> bool {
    let Some(file) = key.strip_prefix(&prefix(deployment)) else {
        return false;
    };
    let Some(stem) = file.strip_suffix(DUMP_SUFFIX) else {
        return false;
    };
    !stem.is_empty()
        && !stem.starts_with('.')
        && !stem.contains("..")
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn restore_job_name(instance_name: &str, id: &str) -> String {
    let short: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(ID_CHARS_IN_NAME)
        .collect::<String>()
        .to_ascii_lowercase();
    let suffix = format!("-restore-{short}");
    let room = MAX_JOB_NAME.saturating_sub(suffix.len());
    let head: String = instance_name.chars().take(room).collect();

    format!("{}{suffix}", head.trim_end_matches('-'))
}

pub fn restore_job_state(job: &Job) -> RestoreJobState {
    let status = job.status.as_ref();
    let has = |kind: &str| {
        status
            .and_then(|status| status.conditions.as_ref())
            .is_some_and(|conditions| {
                conditions
                    .iter()
                    .any(|condition| condition.type_ == kind && condition.status == "True")
            })
    };
    if status.and_then(|status| status.succeeded).unwrap_or(0) > 0 || has("Complete") {
        RestoreJobState::Succeeded
    } else if has("Failed") {
        RestoreJobState::Failed
    } else {
        RestoreJobState::Running
    }
}

pub fn failed_message(job_name: &str) -> String {
    format!(
        "the restore job failed; the database was left as it was (kubectl logs job/{job_name} -c pg-restore)"
    )
}

pub fn start_window_passed(requested_at: &str, now: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(requested_at).map_or(true, |requested| {
        now - requested.with_timezone(&Utc) > chrono::Duration::minutes(START_WINDOW_MINUTES)
    })
}

fn restore_script() -> String {
    format!(
        r#"set -eu
pg_restore --no-owner --no-acl --file {RESTORE_SQL_FILE} {DUMP_FILE}
psql --no-psqlrc --quiet --set ON_ERROR_STOP=1 --single-transaction --dbname "${{PGDATABASE}}" \
  --command 'SET client_min_messages = warning' \
  --command 'DROP SCHEMA public CASCADE' \
  --command 'CREATE SCHEMA public' \
  --command 'ALTER SCHEMA public OWNER TO pg_database_owner' \
  --command 'GRANT USAGE ON SCHEMA public TO PUBLIC' \
  --command "COMMENT ON SCHEMA public IS 'standard public schema'" \
  --file {RESTORE_SQL_FILE}
"#
    )
}

fn download_script() -> String {
    format!(
        r#"set -eu
printf '[default]\ns3 =\n  addressing_style = path\n' > /tmp/aws-config
aws s3 cp "s3://${{BUCKET}}/${{KEY}}" {DUMP_FILE} ${{ENDPOINT:+--endpoint-url "${{ENDPOINT}}"}}
"#
    )
}

pub fn build_restore_job(
    target: &RestoreTarget<'_>,
    owner_reference: Option<Value>,
) -> Result<Value, OperatorError> {
    deployment_id(target.instance_name)?;
    let (bucket, _) = split_destination(&target.backup.destination_path).ok_or_else(|| {
        OperatorError::Configuration {
            message: format!(
                "'{}' is not an S3 destination, so dumps cannot be read from it",
                target.backup.destination_path
            ),
        }
    })?;
    let name = restore_job_name(target.instance_name, target.id);
    let labels = json!({
        "app.kubernetes.io/name": "database-restore",
        "app.kubernetes.io/managed-by": "autharie",
        "app.kubernetes.io/instance": target.instance_name,
    });

    let mut download_env = store_env(
        target.backup,
        target.region,
        bucket,
        encryption_of(target.backup),
    );
    download_env.push(json!({ "name": "KEY", "value": target.key }));

    let download = json!({
        "name": "download",
        "image": UPLOAD_IMAGE,
        "command": ["/bin/sh", "-c", download_script()],
        "env": download_env,
        "volumeMounts": [
            { "name": "dump", "mountPath": "/dump" },
            { "name": "tmp", "mountPath": "/tmp" },
        ],
        "resources": {
            "requests": { "cpu": "50m", "memory": "64Mi" },
            "limits": { "memory": "256Mi" },
        },
        "securityContext": security_context(),
    });

    let restore = json!({
        "name": "pg-restore",
        "image": target.postgres_image,
        "command": ["/bin/sh", "-c", restore_script()],
        "env": postgres_env(target.database_secret),
        "volumeMounts": [{ "name": "dump", "mountPath": "/dump" }],
        "resources": {
            "requests": { "cpu": "50m", "memory": "64Mi" },
            "limits": { "memory": "256Mi" },
        },
        "securityContext": security_context(),
    });

    Ok(json!({
        "apiVersion": "batch/v1",
        "kind": "Job",
        "metadata": {
            "name": name,
            "namespace": target.namespace,
            "labels": labels,
            "ownerReferences": owner_reference.map(|owner| vec![owner]),
        },
        "spec": {
            "backoffLimit": 0,
            "activeDeadlineSeconds": DEADLINE_SECONDS,
            "ttlSecondsAfterFinished": KEEP_FINISHED_SECONDS,
            "template": {
                "metadata": { "labels": labels },
                "spec": {
                    "restartPolicy": "Never",
                    "automountServiceAccountToken": false,
                    "securityContext": pod_security_context(),
                    "initContainers": [download],
                    "containers": [restore],
                    "volumes": pod_volumes(),
                },
            },
        },
    }))
}

#[cfg(test)]
mod tests {
    use autharie_crds::v1alpha::identity_instance::{
        DumpRestoreRequest, DumpRestoreStatus, IdentityInstanceStatus,
    };
    use k8s_openapi::api::batch::v1::{JobCondition, JobStatus};

    use super::*;

    const INSTANCE: &str = "deployment-b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d";
    const ID: &str = "b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d";
    const OTHER_ID: &str = "11111111-2222-4333-8444-555555555555";
    const IMAGE: &str = "ghcr.io/cloudnative-pg/postgresql:18.3-system-trixie";
    const REQUEST: &str = "0f9e8d7c-1111-4222-8333-444455556666";
    const KEY: &str = "dumps/b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d/20260101T020304Z.dump";

    fn backup() -> BackupConfig {
        BackupConfig {
            destination_path: "s3://autharie-backups/org-1/deployment-1".to_string(),
            endpoint_url: Some("http://rustfs:9000".to_string()),
            credentials_secret: "autharie-object-store".to_string(),
            encryption: Some("AES256".to_string()),
        }
    }

    fn build(key: &str, owner: Option<Value>) -> Value {
        build_restore_job(
            &RestoreTarget {
                instance_name: INSTANCE,
                namespace: "tenant-a",
                database_secret: "deployment-db",
                backup: &backup(),
                region: "us-east-1",
                postgres_image: IMAGE,
                id: REQUEST,
                key,
            },
            owner,
        )
        .expect("a job")
    }

    fn env_of<'a>(container: &'a Value, name: &str) -> &'a Value {
        container["env"]
            .as_array()
            .and_then(|vars| vars.iter().find(|var| var["name"] == name))
            .unwrap_or_else(|| panic!("no env var {name}"))
    }

    fn pod(job: &Value) -> &Value {
        &job["spec"]["template"]["spec"]
    }

    fn instance(mode: &str) -> IdentityInstance {
        serde_json::from_value(json!({
            "apiVersion": "autharie.fr/v1alpha",
            "kind": "IdentityInstance",
            "metadata": { "name": INSTANCE, "namespace": "tenant-a" },
            "spec": {
                "organisationId": "org-1",
                "provider": "ferriskey",
                "version": "1.0.0",
                "hostname": "auth.acme.test",
                "database": {
                    "mode": mode,
                    "managedCluster": {
                        "storage": { "size": "1Gi" },
                        "resources": {},
                    },
                },
            },
        }))
        .expect("an instance")
    }

    fn asked(mut instance: IdentityInstance, id: &str) -> IdentityInstance {
        instance.spec.dump_restore = Some(DumpRestoreRequest {
            id: id.to_string(),
            key: KEY.to_string(),
            requested_at: "2026-01-01T00:00:00Z".to_string(),
        });
        instance
    }

    fn with_status(
        mut instance: IdentityInstance,
        id: &str,
        phase: DumpRestorePhase,
    ) -> IdentityInstance {
        instance.status = Some(IdentityInstanceStatus {
            dump_restore: Some(DumpRestoreStatus {
                id: id.to_string(),
                phase,
                message: None,
            }),
            ..Default::default()
        });
        instance
    }

    fn job_with(status: JobStatus) -> Job {
        Job {
            status: Some(status),
            ..Default::default()
        }
    }

    fn condition(kind: &str) -> JobCondition {
        JobCondition {
            type_: kind.to_string(),
            status: "True".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn the_job_is_named_after_the_instance_and_the_start_of_the_request_id() {
        let name = build(KEY, None)["metadata"]["name"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(name, restore_job_name(INSTANCE, REQUEST));
        assert_eq!(
            name,
            "deployment-b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5-restore-0f9e8d7c"
        );
        assert_eq!(name.len(), MAX_JOB_NAME);
    }

    #[test]
    fn the_name_is_trimmed_on_the_instance_and_never_on_the_id() {
        let long = "a".repeat(80);
        let name = restore_job_name(&long, REQUEST);

        assert_eq!(name.len(), MAX_JOB_NAME);
        assert!(name.ends_with("-restore-0f9e8d7c"));
    }

    #[test]
    fn the_job_runs_once_with_a_deadline_and_is_kept_a_day() {
        let job = build(KEY, None);

        assert_eq!(job["kind"], "Job");
        assert_eq!(job["metadata"]["namespace"], "tenant-a");
        assert_eq!(job["spec"]["backoffLimit"], 0);
        assert_eq!(job["spec"]["activeDeadlineSeconds"], 1800);
        assert_eq!(job["spec"]["ttlSecondsAfterFinished"], 86_400);
        assert_eq!(pod(&job)["restartPolicy"], "Never");
        assert_eq!(pod(&job)["automountServiceAccountToken"], false);
        assert_eq!(pod(&job)["securityContext"]["runAsNonRoot"], true);
    }

    #[test]
    fn it_deserialises_as_a_real_job() {
        let job: Job = serde_json::from_value(build(KEY, None)).expect("a Job");

        assert_eq!(job.spec.expect("a spec").backoff_limit, Some(0));
    }

    #[test]
    fn the_instance_owns_the_job() {
        let owner = json!({ "apiVersion": "autharie.fr/v1alpha", "kind": "IdentityInstance", "name": INSTANCE, "uid": "u" });
        let job = build(KEY, Some(owner.clone()));

        assert_eq!(job["metadata"]["ownerReferences"], json!([owner]));
    }

    #[test]
    fn the_dump_is_downloaded_by_an_init_container_with_the_key_in_the_environment() {
        let job = build(KEY, None);
        let download = &pod(&job)["initContainers"][0];
        let script = download["command"][2].as_str().unwrap();

        assert_eq!(download["name"], "download");
        assert_eq!(download["image"], UPLOAD_IMAGE);
        assert_eq!(env_of(download, "KEY")["value"], KEY);
        assert_eq!(env_of(download, "BUCKET")["value"], "autharie-backups");
        assert_eq!(env_of(download, "ENDPOINT")["value"], "http://rustfs:9000");
        assert!(script.contains(
            r#"aws s3 cp "s3://${BUCKET}/${KEY}" /dump/database.dump ${ENDPOINT:+--endpoint-url "${ENDPOINT}"}"#
        ));
        assert!(script.contains("addressing_style = path"));
        assert!(!script.contains(KEY));
        assert!(!script.contains(REQUEST));
    }

    #[test]
    fn the_store_credentials_come_from_the_secret_the_operator_writes() {
        let job = build(KEY, None);
        let download = &pod(&job)["initContainers"][0];

        let access = &env_of(download, "AWS_ACCESS_KEY_ID")["valueFrom"]["secretKeyRef"];
        assert_eq!(access["name"], "autharie-object-store");
    }

    #[test]
    fn the_restore_replaces_the_public_schema_in_one_transaction_that_stops_at_the_first_error() {
        let job = build(KEY, None);
        let restore = &pod(&job)["containers"][0];
        let script = restore["command"][2].as_str().unwrap();

        assert_eq!(pod(&job)["containers"].as_array().unwrap().len(), 1);
        assert_eq!(restore["name"], "pg-restore");
        assert_eq!(restore["image"], IMAGE);
        assert_eq!(restore["command"][0], "/bin/sh");
        assert_eq!(restore["command"][1], "-c");
        assert!(script.contains(
            "pg_restore --no-owner --no-acl --file /dump/restore.sql /dump/database.dump"
        ));
        assert!(script.contains("psql --no-psqlrc"));
        assert!(script.contains("--single-transaction"));
        assert!(script.contains("ON_ERROR_STOP=1"));
        assert!(script.contains("'DROP SCHEMA public CASCADE'"));
        assert!(script.contains("'CREATE SCHEMA public'"));
        assert!(script.contains("'ALTER SCHEMA public OWNER TO pg_database_owner'"));
        assert!(script.contains("--file /dump/restore.sql"));
        assert!(script.contains("--dbname \"${PGDATABASE}\""));
        assert!(!script.contains("--clean"));
        assert!(!script.contains(KEY));
        assert!(!script.contains(REQUEST));
        assert_eq!(restore["volumeMounts"][0].get("readOnly"), None);
    }

    #[test]
    fn a_request_inside_the_start_window_may_start() {
        let now = Utc::now();

        assert!(!start_window_passed(&now.to_rfc3339(), now));
        assert!(!start_window_passed(
            &(now - chrono::Duration::minutes(29)).to_rfc3339(),
            now
        ));
    }

    #[test]
    fn a_request_older_than_thirty_minutes_may_not_start() {
        let now = Utc::now();

        assert!(start_window_passed(
            &(now - chrono::Duration::minutes(31)).to_rfc3339(),
            now
        ));
    }

    #[test]
    fn a_request_time_that_does_not_parse_may_not_start() {
        assert!(start_window_passed("yesterday", Utc::now()));
        assert!(start_window_passed("", Utc::now()));
    }

    #[test]
    fn a_request_time_slightly_in_the_future_may_start() {
        let now = Utc::now();

        assert!(!start_window_passed(
            &(now + chrono::Duration::minutes(2)).to_rfc3339(),
            now
        ));
    }

    #[test]
    fn the_connection_comes_from_the_tenant_secret_and_nothing_is_inline() {
        let job = build(KEY, None);
        let restore = &pod(&job)["containers"][0];

        for (var, key) in [
            ("PGHOST", "host"),
            ("PGPORT", "port"),
            ("PGDATABASE", "database"),
            ("PGUSER", "user"),
            ("PGPASSWORD", "password"),
        ] {
            let reference = &env_of(restore, var)["valueFrom"]["secretKeyRef"];
            assert_eq!(reference["name"], "deployment-db");
            assert_eq!(reference["key"], key);
        }
    }

    #[test]
    fn the_containers_are_unprivileged_and_share_the_dump_volume() {
        let job = build(KEY, None);
        let pod = pod(&job);

        for container in [&pod["initContainers"][0], &pod["containers"][0]] {
            assert_eq!(
                container["securityContext"]["allowPrivilegeEscalation"],
                false
            );
            assert!(container["resources"]["limits"]["memory"].is_string());
        }
        assert_eq!(
            pod["containers"][0]["volumeMounts"][0].get("readOnly"),
            None
        );
        assert_eq!(pod["containers"][0]["volumeMounts"][0]["name"], "dump");
        assert_eq!(pod["volumes"][0]["name"], "dump");
    }

    #[test]
    fn a_destination_that_is_not_s3_is_refused() {
        let mut config = backup();
        config.destination_path = "/var/backups".to_string();

        let result = build_restore_job(
            &RestoreTarget {
                instance_name: INSTANCE,
                namespace: "tenant-a",
                database_secret: "deployment-db",
                backup: &config,
                region: "us-east-1",
                postgres_image: IMAGE,
                id: REQUEST,
                key: KEY,
            },
            None,
        );

        assert!(result.is_err());
    }

    #[test]
    fn only_a_dump_of_this_deployment_is_accepted() {
        let deployment = Uuid::parse_str(ID).unwrap();

        assert!(key_belongs_to(deployment, KEY));
        assert!(key_belongs_to(
            deployment,
            &format!("dumps/{ID}/20260101T020304Z.dump")
        ));
    }

    #[test]
    fn a_dump_of_another_deployment_is_refused() {
        let deployment = Uuid::parse_str(ID).unwrap();

        assert!(!key_belongs_to(
            deployment,
            &format!("dumps/{OTHER_ID}/20260101T020304Z.dump")
        ));
        assert!(!key_belongs_to(
            deployment,
            &format!("other/{ID}/20260101T020304Z.dump")
        ));
        assert!(!key_belongs_to(deployment, &format!("/dumps/{ID}/a.dump")));
        assert!(!key_belongs_to(deployment, &format!("dumps/{ID}a/a.dump")));
    }

    #[test]
    fn a_key_that_climbs_out_of_the_prefix_is_refused() {
        let deployment = Uuid::parse_str(ID).unwrap();

        for key in [
            format!("dumps/{ID}/../{OTHER_ID}/a.dump"),
            format!("dumps/{ID}/..dump"),
            format!("dumps/{ID}/a..b.dump"),
            format!("dumps/{ID}/%2e%2e.dump"),
        ] {
            assert!(!key_belongs_to(deployment, &key), "{key}");
        }
    }

    #[test]
    fn a_nested_path_is_refused() {
        let deployment = Uuid::parse_str(ID).unwrap();

        assert!(!key_belongs_to(deployment, &format!("dumps/{ID}/a/b.dump")));
        assert!(!key_belongs_to(deployment, &format!("dumps/{ID}//b.dump")));
    }

    #[test]
    fn a_file_that_is_not_a_dump_is_refused() {
        let deployment = Uuid::parse_str(ID).unwrap();

        for key in [
            format!("dumps/{ID}/a.sql"),
            format!("dumps/{ID}/a.dump.bak"),
            format!("dumps/{ID}/.dump"),
            format!("dumps/{ID}/"),
            format!("dumps/{ID}"),
            format!("dumps/{ID}/a b.dump"),
        ] {
            assert!(!key_belongs_to(deployment, &key), "{key}");
        }
    }

    #[test]
    fn nothing_is_in_progress_without_a_request() {
        assert!(!restore_in_progress(&instance("shared")));
    }

    #[test]
    fn a_request_without_a_status_is_in_progress() {
        assert!(restore_in_progress(&asked(instance("shared"), REQUEST)));
    }

    #[test]
    fn a_request_whose_status_names_another_id_is_in_progress() {
        let instance = with_status(
            asked(instance("shared"), REQUEST),
            OTHER_ID,
            DumpRestorePhase::Succeeded,
        );

        assert!(restore_in_progress(&instance));
    }

    #[test]
    fn a_running_request_is_in_progress() {
        let instance = with_status(
            asked(instance("shared"), REQUEST),
            REQUEST,
            DumpRestorePhase::Running,
        );

        assert!(restore_in_progress(&instance));
    }

    #[test]
    fn a_finished_request_is_never_in_progress_again() {
        for phase in [DumpRestorePhase::Succeeded, DumpRestorePhase::Failed] {
            let instance = with_status(asked(instance("shared"), REQUEST), REQUEST, phase);

            assert!(!restore_in_progress(&instance));
        }
    }

    #[test]
    fn a_managed_cluster_instance_is_never_in_progress() {
        assert!(!restore_in_progress(&asked(
            instance("managedCluster"),
            REQUEST
        )));
        assert!(!restore_in_progress(&with_status(
            asked(instance("managedCluster"), REQUEST),
            OTHER_ID,
            DumpRestorePhase::Running,
        )));
    }

    #[test]
    fn a_job_is_read_as_running_succeeded_or_failed() {
        assert_eq!(restore_job_state(&Job::default()), RestoreJobState::Running);
        assert_eq!(
            restore_job_state(&job_with(JobStatus {
                active: Some(1),
                ..Default::default()
            })),
            RestoreJobState::Running
        );
        assert_eq!(
            restore_job_state(&job_with(JobStatus {
                succeeded: Some(1),
                ..Default::default()
            })),
            RestoreJobState::Succeeded
        );
        assert_eq!(
            restore_job_state(&job_with(JobStatus {
                conditions: Some(vec![condition("Failed")]),
                ..Default::default()
            })),
            RestoreJobState::Failed
        );
    }

    #[test]
    fn the_failure_message_says_where_to_look() {
        assert_eq!(
            failed_message("job-1"),
            "the restore job failed; the database was left as it was (kubectl logs job/job-1 -c pg-restore)"
        );
    }
}
