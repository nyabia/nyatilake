use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperationsPoint {
    #[serde(rename = "admin.node-load/v1")]
    NodeLoad,
    #[serde(rename = "registration.capacity/v1")]
    Capacity,
}

impl OperationsPoint {
    #[cfg(feature = "server")]
    pub(crate) const ALL: [Self; 2] = [Self::NodeLoad, Self::Capacity];

    #[cfg(feature = "server")]
    pub(crate) fn capability(self) -> &'static str {
        match self {
            Self::NodeLoad => "admin-node-load",
            Self::Capacity => "registration-capacity",
        }
    }
}
