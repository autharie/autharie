use super::{AnnouncementCursor, DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListAnnouncementsCommand {
    pub cursor: Option<AnnouncementCursor>,
    pub limit: usize,
}

impl ListAnnouncementsCommand {
    pub fn new(limit: Option<usize>) -> Self {
        Self {
            cursor: None,
            limit: limit.unwrap_or(DEFAULT_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE),
        }
    }

    pub fn with_cursor(mut self, cursor: AnnouncementCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAnnouncementCommand {
    pub title: String,
    pub body: String,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateAnnouncementCommand {
    pub title: Option<String>,
    pub body: Option<String>,
    pub link: Option<Option<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_size_defaults_to_twenty() {
        assert_eq!(ListAnnouncementsCommand::new(None).limit, 20);
    }

    #[test]
    fn the_page_size_stays_between_one_and_fifty() {
        assert_eq!(ListAnnouncementsCommand::new(Some(0)).limit, 1);
        assert_eq!(ListAnnouncementsCommand::new(Some(50)).limit, 50);
        assert_eq!(ListAnnouncementsCommand::new(Some(51)).limit, 50);
    }
}
