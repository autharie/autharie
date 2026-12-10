use super::{
    Application, BoundedJson, Category, DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE, MessageBody, Scope,
    Severity, Subject, TicketCursor,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListTicketsCommand {
    pub cursor: Option<TicketCursor>,
    pub limit: usize,
}

impl ListTicketsCommand {
    pub fn new(limit: Option<usize>) -> Self {
        Self {
            cursor: None,
            limit: limit.unwrap_or(DEFAULT_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE),
        }
    }

    pub fn with_cursor(mut self, cursor: TicketCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateTicketCommand {
    pub scope: Scope,
    pub category: Category,
    pub severity: Severity,
    pub subject: Subject,
    pub description: MessageBody,
    pub application: Option<Application>,
    pub context: BoundedJson,
    pub hints: BoundedJson,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_size_defaults_to_twenty_and_stays_between_one_and_fifty() {
        assert_eq!(ListTicketsCommand::new(None).limit, 20);
        assert_eq!(ListTicketsCommand::new(Some(0)).limit, 1);
        assert_eq!(ListTicketsCommand::new(Some(51)).limit, 50);
    }
}
