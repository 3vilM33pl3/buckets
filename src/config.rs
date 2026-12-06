// SPDX-License-Identifier: MIT
//! The repository configuration written by `buckets init` (`.buckets/config`).

#[derive(serde::Serialize)]
pub struct Config {
    pub database_type: String,
    pub network: NetworkConfig,
}

#[derive(serde::Serialize)]
pub struct NetworkConfig {
    pub ntp_server: String,
    pub ip_check: String,
    pub url_check: String,
}
