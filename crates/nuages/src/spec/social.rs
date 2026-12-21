use super::{Operation, body, parameter, success};
use crate::auth::social::Kind;
use serde_json::{Value, json};

#[derive(Copy, Clone)]
pub(crate) enum SocialStep {
    Start,
    Callback,
    Pending,
    Confirm,
    Unlink,
}

fn action() -> Value {
    json!({"type":"string","enum":["login","link"]})
}

fn ticket() -> Value {
    json!({"type":"string","pattern":"^[0-9a-f]{64}$"})
}

impl SocialStep {
    pub(super) fn responses(self, uuid_account: bool) -> Value {
        match self {
            Self::Start => success(
                "200",
                json!({
                    "type":"object","required":["authorization_url"],"additionalProperties":false,
                    "properties":{"authorization_url":{"type":"string","format":"uri"}}
                }),
            ),
            Self::Callback => json!({"303":{
                "description":"Continue at the fixed local confirmation page. Denials carry only denied=1.",
                "headers":{"Location":{"schema":{"type":"string","format":"uri-reference"}}}
            }}),
            Self::Pending => success(
                "200",
                json!({
                    "type":"object","required":["action","login","ticket"],"additionalProperties":false,
                    "properties":{"action":action(),"login":{"type":"string"},"ticket":ticket()}
                }),
            ),
            Self::Confirm => {
                let mut result = Operation::Session.responses(uuid_account);
                result["200"]["description"] = "Sign-in succeeded. Use the new session.".into();
                result["204"] = json!({"description":"Link installed. Sign in again."});
                result
            }
            Self::Unlink => json!({"204":{"description":"Link removed. Sign in again."}}),
        }
    }

    pub(super) fn describe(self, kind: Kind, operation: &mut Value, responses: &mut Value) {
        operation["security"] = json!([{"session":[]}]);
        let mut add_query = |name, required| {
            if let Some(items) = operation["parameters"].as_array_mut() {
                items.push(parameter(name, "query", required, json!({"type":"string"})));
            }
        };
        let password = json!({"type":"string","minLength":1,"format":"password","writeOnly":true});
        let input = match self {
            Self::Callback => {
                for &name in kind.parameters() {
                    add_query(name, name == "state");
                }
                operation["description"] = format!(
                    "{} sends a code or an error with the original state. Signing in or linking requires a separate confirmation.",
                    kind.label()
                ).into();
                return;
            }
            Self::Pending => {
                add_query("denied", false);
                responses["422"] = json!({"$ref":"#/components/responses/Problem"});
                return;
            }
            Self::Start => json!({
                "type":"object","additionalProperties":false,"required":["action"],
                "properties":{"action":action()}
            }),
            Self::Confirm => json!({"oneOf":[
                {"type":"object","additionalProperties":false,"required":["action","ticket"],
                 "properties":{"action":{"const":"login"},"ticket":ticket()}},
                {"type":"object","additionalProperties":false,"required":["action","ticket","password"],
                 "properties":{"action":{"const":"link"},"ticket":ticket(),"password":password}}
            ]}),
            Self::Unlink => json!({
                "type":"object","additionalProperties":false,"required":["password"],
                "properties":{"password":password}
            }),
        };
        operation["requestBody"] = body("application/json", input);
        responses["429"] = json!({"$ref":"#/components/responses/RateLimited"});
    }
}
