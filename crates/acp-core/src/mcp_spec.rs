//! Kodex-owned MCP server configuration. The ACP SDK type stays at the ACP
//! transport boundary; app-core, the Codex bridge, and persistence-facing
//! code use this neutral spec.

use agent_client_protocol::schema::{
    EnvVariable, HttpHeader, McpServer, McpServerHttp, McpServerSse, McpServerStdio,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpHeaderSpec {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpEnvVarSpec {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum McpServerSpec {
    Http {
        name: String,
        url: String,
        headers: Vec<McpHeaderSpec>,
    },
    Sse {
        name: String,
        url: String,
        headers: Vec<McpHeaderSpec>,
    },
    Stdio {
        name: String,
        command: PathBuf,
        args: Vec<String>,
        env: Vec<McpEnvVarSpec>,
    },
}

impl McpServerSpec {
    pub fn name(&self) -> &str {
        match self {
            Self::Http { name, .. } | Self::Sse { name, .. } | Self::Stdio { name, .. } => name,
        }
    }
}

impl From<&McpServerSpec> for McpServer {
    fn from(spec: &McpServerSpec) -> Self {
        match spec {
            McpServerSpec::Http { name, url, headers } => McpServer::Http(
                McpServerHttp::new(name.clone(), url.clone()).headers(
                    headers
                        .iter()
                        .map(|header| HttpHeader::new(header.name.clone(), header.value.clone()))
                        .collect(),
                ),
            ),
            McpServerSpec::Sse { name, url, headers } => McpServer::Sse(
                McpServerSse::new(name.clone(), url.clone()).headers(
                    headers
                        .iter()
                        .map(|header| HttpHeader::new(header.name.clone(), header.value.clone()))
                        .collect(),
                ),
            ),
            McpServerSpec::Stdio {
                name,
                command,
                args,
                env,
            } => McpServer::Stdio(
                McpServerStdio::new(name.clone(), command.clone())
                    .args(args.clone())
                    .env(
                        env.iter()
                            .map(|variable| {
                                EnvVariable::new(variable.name.clone(), variable.value.clone())
                            })
                            .collect(),
                    ),
            ),
        }
    }
}

impl From<&McpServer> for McpServerSpec {
    fn from(server: &McpServer) -> Self {
        match server {
            McpServer::Http(server) => Self::Http {
                name: server.name.clone(),
                url: server.url.clone(),
                headers: server
                    .headers
                    .iter()
                    .map(|header| McpHeaderSpec {
                        name: header.name.clone(),
                        value: header.value.clone(),
                    })
                    .collect(),
            },
            McpServer::Sse(server) => Self::Sse {
                name: server.name.clone(),
                url: server.url.clone(),
                headers: server
                    .headers
                    .iter()
                    .map(|header| McpHeaderSpec {
                        name: header.name.clone(),
                        value: header.value.clone(),
                    })
                    .collect(),
            },
            McpServer::Stdio(server) => Self::Stdio {
                name: server.name.clone(),
                command: server.command.clone(),
                args: server.args.clone(),
                env: server
                    .env
                    .iter()
                    .map(|variable| McpEnvVarSpec {
                        name: variable.name.clone(),
                        value: variable.value.clone(),
                    })
                    .collect(),
            },
            _ => Self::Stdio {
                name: "unsupported".into(),
                command: PathBuf::new(),
                args: Vec::new(),
                env: Vec::new(),
            },
        }
    }
}

pub fn to_acp_servers(servers: &[McpServerSpec]) -> Vec<McpServer> {
    servers.iter().map(McpServer::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_http_stdio_headers_and_env() {
        let specs = vec![
            McpServerSpec::Http {
                name: "web".into(),
                url: "http://127.0.0.1:1/mcp".into(),
                headers: vec![McpHeaderSpec {
                    name: "Authorization".into(),
                    value: "Bearer x".into(),
                }],
            },
            McpServerSpec::Stdio {
                name: "local".into(),
                command: PathBuf::from("/bin/server"),
                args: vec!["--stdio".into()],
                env: vec![McpEnvVarSpec {
                    name: "TOKEN".into(),
                    value: "x".into(),
                }],
            },
        ];
        let acp = to_acp_servers(&specs);
        assert_eq!(
            acp.iter().map(McpServerSpec::from).collect::<Vec<_>>(),
            specs
        );
    }
}
