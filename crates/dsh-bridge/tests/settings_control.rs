//! Live provider settings/credential writes through dsh's strict Remote API.

mod common;

use common::{MockHarness, default_config};
use dsh_bridge::HttpClient;
use serde_json::json;

#[tokio::test]
async fn settings_replace_and_credentials_set_use_the_live_controller_contract() {
    let mock = MockHarness::start(default_config()).await;
    let client = HttpClient::new(&mock.endpoint()).unwrap();

    client
        .credentials_set(
            "rpc-credential".to_string(),
            "KODEX_DSH_CUSTOM_LAB_KEY",
            "test-secret",
        )
        .await
        .expect("void credentials.set response");
    client
        .settings_replace(
            "rpc-settings".to_string(),
            "llm-pi-ai",
            json!({
                "providers": {
                    "custom_lab": {
                        "apiKeyEnv": "KODEX_DSH_CUSTOM_LAB_KEY",
                        "displayName": "Lab Provider",
                        "api": "openai-completions",
                        "baseURL": "https://api.lab.test/v1",
                        "models": [{ "id": "lab-model", "name": "Lab Model" }]
                    }
                }
            }),
        )
        .await
        .expect("live settings.replace response");
    client
        .credentials_unset(
            "rpc-credential-remove".to_string(),
            "KODEX_DSH_CUSTOM_LAB_KEY",
        )
        .await
        .expect("void credentials.unset response");

    let calls = mock.settings_control_args();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].0, "credentials/set");
    assert_eq!(calls[0].1["ref"], "KODEX_DSH_CUSTOM_LAB_KEY");
    assert_eq!(calls[0].1["value"], "test-secret");
    assert_eq!(calls[1].0, "settings/replace");
    assert_eq!(calls[1].1["ns"], "llm-pi-ai");
    assert_eq!(
        calls[1].1["section"]["providers"]["custom_lab"]["displayName"],
        "Lab Provider"
    );
    assert!(calls[1].1.get("expectedRevision").is_none());
    assert_eq!(calls[2].0, "credentials/unset");
    assert_eq!(calls[2].1["ref"], "KODEX_DSH_CUSTOM_LAB_KEY");
}
