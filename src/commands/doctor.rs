use crate::args::DoctorCommand;
use crate::commands::BucketCommand;
use crate::errors::BucketError;
use crate::db::{db_path, DatabaseManager};
use crate::utils::config::{GlobalConfig, RepositoryConfig};
use crate::utils::utils::find_bucket_repo;
use crate::CURRENT_DIR;
use chrono::Utc;
use serde_json::json;
use std::net::{ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

pub struct Doctor {
    args: DoctorCommand,
}

impl BucketCommand for Doctor {
    type Args = DoctorCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        if self.args.shared.json {
            self.execute_json()
        } else {
            self.execute_text()
        }
    }
}

impl Doctor {
    fn execute_text(&self) -> Result<(), BucketError> {
        println!("Buckets System Diagnostics");
        println!("==========================");
        println!();

        let mut all_passed = true;

        // Test database connection
        if !self.args.skip_database {
            match self.test_database_connection() {
                Ok(()) => {}
                Err(e) => {
                    all_passed = false;
                    println!("❌ Database test failed: {}", e);
                }
            }
            println!();
        }

        // Test NTP server
        if !self.args.skip_ntp {
            match self.test_ntp_server() {
                Ok(()) => {}
                Err(e) => {
                    all_passed = false;
                    if self.args.shared.verbose {
                        eprintln!("NTP test failed: {}", e);
                    }
                }
            }
            println!();
        }

        // Summary
        println!("Summary");
        println!("-------");
        if all_passed {
            println!("✅ All systems operational");
        } else {
            println!("❌ Some issues detected");
            return Err(BucketError::from("System diagnostics failed"));
        }

        Ok(())
    }

    fn execute_json(&self) -> Result<(), BucketError> {
        let mut results = json!({
            "timestamp": Utc::now().to_rfc3339(),
            "tests": {}
        });

        let mut all_passed = true;

        // Test database connection
        if !self.args.skip_database {
            match self.test_database_connection_json() {
                Ok(result) => {
                    results["tests"]["database"] = result;
                }
                Err(e) => {
                    all_passed = false;
                    results["tests"]["database"] = json!({
                        "status": "failed",
                        "error": e.to_string()
                    });
                }
            }
        }

        // Test NTP server
        if !self.args.skip_ntp {
            match self.test_ntp_server_json() {
                Ok(result) => {
                    results["tests"]["ntp"] = result;
                }
                Err(e) => {
                    all_passed = false;
                    results["tests"]["ntp"] = json!({
                        "status": "failed",
                        "error": e.to_string()
                    });
                }
            }
        }

        results["summary"] = json!({
            "status": if all_passed { "passed" } else { "failed" },
            "all_passed": all_passed
        });

        println!(
            "{}",
            serde_json::to_string_pretty(&results).map_err(|e| {
                BucketError::from(format!("Failed to serialize JSON: {}", e).as_str())
            })?
        );

        if !all_passed {
            return Err(BucketError::from("System diagnostics failed"));
        }

        Ok(())
    }

    /// The database of the repository the doctor runs in, with a few facts
    /// about it. Outside a repository there is nothing to check.
    fn inspect_database(&self) -> Result<Option<serde_json::Value>, BucketError> {
        let current_dir = CURRENT_DIR.with(|dir| dir.clone());
        let Some(buckets_dir) = find_bucket_repo(&current_dir) else {
            if self.args.use_repo {
                return Err(BucketError::NotInRepo);
            }
            return Ok(None);
        };
        let path = db_path(&buckets_dir);
        let start = Instant::now();
        let db = DatabaseManager::open(&path)?;
        let schema = db.schema_version()?;
        let count = |table: &str| -> Result<i64, BucketError> {
            let rows = crate::utils::runtime::RuntimeManager::block_on(
                db.query(&format!("SELECT COUNT(*) FROM {}", table), &[]),
            )?;
            Ok(rows.first().map(|r| r.get::<_, i64>(0)).unwrap_or(0))
        };
        Ok(Some(json!({
            "status": "passed",
            "path": path.display().to_string(),
            "schema_version": schema,
            "buckets": count("buckets")?,
            "commits": count("commits")?,
            "expectations": count("expectations")?,
            "open_time_ms": start.elapsed().as_millis(),
        })))
    }

    fn test_database_connection(&self) -> Result<(), BucketError> {
        println!("Repository Database Test");
        println!("------------------------");
        match self.inspect_database()? {
            None => println!("Not in a repository: nothing to check."),
            Some(info) => {
                println!("✅ Database opens: {}", info["path"].as_str().unwrap_or("?"));
                println!("   Schema version: {}", info["schema_version"]);
                println!(
                    "   {} buckets, {} commits, {} expectations",
                    info["buckets"], info["commits"], info["expectations"]
                );
            }
        }
        Ok(())
    }

    fn test_database_connection_json(&self) -> Result<serde_json::Value, BucketError> {
        Ok(self
            .inspect_database()?
            .unwrap_or_else(|| json!({ "status": "skipped", "reason": "not in a repository" })))
    }

    fn test_ntp_server(&self) -> Result<(), BucketError> {
        println!("NTP Server Test");
        println!("---------------");

        let ntp_server = self.get_ntp_server()?;
        println!("Testing NTP server: {}", ntp_server);

        let start = Instant::now();

        // Resolve the NTP server address
        let addr = format!("{}:123", ntp_server)
            .to_socket_addrs()
            .map_err(|e| {
                BucketError::from(
                    format!("Failed to resolve NTP server '{}': {}", ntp_server, e).as_str(),
                )
            })?
            .next()
            .ok_or_else(|| {
                BucketError::from(
                    format!("No address found for NTP server '{}'", ntp_server).as_str(),
                )
            })?;

        // Query NTP server with a raw SNTP request
        ntp_query(addr).map_err(|e| {
            BucketError::from(format!("Failed to query NTP server: {}", e).as_str())
        })?;

        let duration = start.elapsed();

        println!("✅ NTP server reachable");
        println!("   Response time: {}ms", duration.as_millis());
        println!("   NTP query successful");

        Ok(())
    }

    fn test_ntp_server_json(&self) -> Result<serde_json::Value, BucketError> {
        let ntp_server = self.get_ntp_server()?;
        let start = Instant::now();

        // Resolve the NTP server address
        let addr = format!("{}:123", ntp_server)
            .to_socket_addrs()
            .map_err(|e| {
                BucketError::from(
                    format!("Failed to resolve NTP server '{}': {}", ntp_server, e).as_str(),
                )
            })?
            .next()
            .ok_or_else(|| {
                BucketError::from(
                    format!("No address found for NTP server '{}'", ntp_server).as_str(),
                )
            })?;

        // Query NTP server with a raw SNTP request
        ntp_query(addr).map_err(|e| {
            BucketError::from(format!("Failed to query NTP server: {}", e).as_str())
        })?;

        let duration = start.elapsed();

        Ok(json!({
            "status": "passed",
            "server": ntp_server,
            "config_source": if self.args.use_repo { "repository" } else { "global" },
            "response_time_ms": duration.as_millis(),
            "test_timestamp": Utc::now().to_rfc3339()
        }))
    }

    fn get_ntp_server(&self) -> Result<String, BucketError> {
        if self.args.use_repo {
            // Try to get repository config
            let current_dir = std::env::current_dir().map_err(|e| {
                BucketError::from(format!("Failed to get current directory: {}", e).as_str())
            })?;

            match RepositoryConfig::from_file(current_dir) {
                Ok(config) => Ok(config.ntp_server),
                Err(_) => Err(BucketError::from("Cannot find repository configuration")),
            }
        } else {
            // Use global config
            match GlobalConfig::load() {
                Ok(config) => Ok(config.ntp_server),
                Err(_) => {
                    // Fallback to default if no global config
                    Ok("pool.ntp.org".to_string())
                }
            }
        }
    }
}

/// Send a minimal SNTPv4 request and validate the response.
fn ntp_query(addr: std::net::SocketAddr) -> Result<(), std::io::Error> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;

    // 48-byte NTP packet: LI=0, VN=4, Mode=3 (client) → first byte = 0x23
    let mut request = [0u8; 48];
    request[0] = 0x23;
    socket.send_to(&request, addr)?;

    let mut response = [0u8; 48];
    let (n, _) = socket.recv_from(&mut response)?;
    if n < 48 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "NTP response too short",
        ));
    }

    Ok(())
}
