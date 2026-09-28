//! Helpers for programs that build transactions against a node's RPC (CLI, agent, faucet).

use serde_json::Value;

/// Protocol version to price a new transaction for, from `GET /status`: the active version, or
/// a scheduled upgrade's version so a transaction admitted just before the switch still pays
/// enough once it activates.
pub fn fee_protocol_version(status: &Value) -> u32 {
    let active = status["protocol_version"].as_u64().unwrap_or(1);
    let scheduled = status["scheduled_upgrade"]["version"].as_u64().unwrap_or(0);
    active.max(scheduled) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prices_for_a_scheduled_upgrade() {
        assert_eq!(fee_protocol_version(&json!({ "protocol_version": 1, "scheduled_upgrade": null })), 1);
        assert_eq!(fee_protocol_version(&json!({ "protocol_version": 1, "scheduled_upgrade": { "version": 2, "activation_height": 9 } })), 2);
        assert_eq!(fee_protocol_version(&json!({})), 1);
    }
}
