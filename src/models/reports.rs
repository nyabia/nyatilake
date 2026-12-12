use serde::{Deserialize, Serialize};

pub const MAX_REPORT_REASON_CHARS: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportAccount {
    pub id: String,
    pub username: String,
    pub host: Option<String>,
}

impl ReportAccount {
    pub fn handle(&self) -> String {
        match &self.host {
            Some(host) => format!("{}@{}", self.username, host),
            None => self.username.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub id: i64,
    pub reporter_id: String,
    pub target_account_id: String,
    pub reporter: Option<ReportAccount>,
    pub target: Option<ReportAccount>,
    pub note_id: Option<String>,
    pub reason: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportAction {
    pub actor_id: String,
    pub action: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportPage {
    pub items: Vec<Report>,
    pub next_cursor: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDetail {
    pub report: Report,
    pub actions: Vec<ReportAction>,
    pub readable_note: bool,
}

#[cfg(test)]
mod tests {
    use super::ReportAccount;

    #[test]
    fn report_account_handle_preserves_remote_domain() {
        let mut account = ReportAccount {
            id: "id".into(),
            username: "alice".into(),
            host: None,
        };
        assert_eq!(account.handle(), "alice");
        account.host = Some("example.org".into());
        assert_eq!(account.handle(), "alice@example.org");
    }
}
