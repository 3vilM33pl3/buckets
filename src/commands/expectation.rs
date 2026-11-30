// SPDX-License-Identifier: MIT
//! `buckets expectation`: move an expectation through Asked, Working,
//! Delivered and Met (or Blocked).

use dialoguer::console::style;

use crate::args::{ExpectationAction, ExpectationCommand};
use crate::commands::BucketCommand;
use crate::data::delivery::{self, ExpectationRow};
use crate::data::holder;
use crate::errors::BucketError;
use crate::postgres_db::get_database;
use crate::utils::runtime::RuntimeManager;

pub struct ExpectationCmd {
    args: ExpectationCommand,
}

fn to_json(e: &ExpectationRow) -> serde_json::Value {
    serde_json::json!({
        "id": e.id.to_string(),
        "description": e.description,
        "status": e.status,
        "bucket": e.bucket,
        "from": e.from,
        "created_by": e.created_by,
        "delivered_commit": e.delivered_commit_id.map(|c| c.to_string()),
        "delivered_files": e.delivered_files,
        "delivered_by": e.delivered_by,
        "accepted_by": e.accepted_by,
        "note": e.note,
    })
}

impl BucketCommand for ExpectationCmd {
    type Args = ExpectationCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let json = self.args.shared.json;
        RuntimeManager::block_on(async {
            let db = get_database().await?;
            let report = |e: &ExpectationRow, status: &str, extra: serde_json::Value| {
                if json {
                    let mut v = to_json(e);
                    v["status"] = serde_json::json!(status);
                    if let (Some(obj), Some(more)) = (v.as_object_mut(), extra.as_object()) {
                        obj.extend(more.clone());
                    }
                    println!("{}", v);
                } else {
                    println!(
                        "{} is now {}",
                        style(&e.description).cyan(),
                        delivery::label(status)
                    );
                }
            };
            match &self.args.action {
                ExpectationAction::List { bucket } => {
                    let ids = match bucket {
                        Some(name) => vec![holder::resolve_bucket(&db, name).await?.id],
                        None => holder::repo_buckets(&db)
                            .await?
                            .into_iter()
                            .map(|(b, _)| b.id)
                            .collect(),
                    };
                    let list = delivery::list_for(&db, &ids).await?;
                    if json {
                        let v: Vec<serde_json::Value> = list.iter().map(to_json).collect();
                        println!("{}", serde_json::json!({ "expectations": v }));
                    } else if list.is_empty() {
                        println!("No expectations.");
                    } else {
                        for e in list {
                            let from = e.from.as_deref().unwrap_or("own goal");
                            println!(
                                "{}  [{}] {}  {} -> {}",
                                style(&e.id.to_string()[..8]).dim(),
                                delivery::label(&e.status),
                                e.description,
                                from,
                                e.bucket
                            );
                        }
                    }
                }
                ExpectationAction::Start { expectation } => {
                    let e = delivery::find(&db, expectation).await?;
                    delivery::start(&db, &e).await?;
                    report(&e, "working", serde_json::json!({}));
                }
                ExpectationAction::Deliver { expectation, files } => {
                    let e = delivery::find(&db, expectation).await?;
                    let (commit, status) = delivery::deliver(&db, &e, files).await?;
                    report(
                        &e,
                        &status,
                        serde_json::json!({
                            "delivered_commit": commit.map(|c| c.to_string()),
                            "delivered_files": files,
                        }),
                    );
                    if !json && status == "delivered" {
                        println!("It is met once someone in {} accepts it.", e.bucket);
                    }
                }
                ExpectationAction::Accept { expectation } => {
                    let e = delivery::find(&db, expectation).await?;
                    delivery::accept(&db, &e).await?;
                    report(&e, "met", serde_json::json!({}));
                }
                ExpectationAction::Reopen { expectation, note } => {
                    let e = delivery::find(&db, expectation).await?;
                    delivery::reopen(&db, &e, note.as_deref()).await?;
                    report(&e, "working", serde_json::json!({ "note": note }));
                }
                ExpectationAction::Block {
                    expectation,
                    reason,
                } => {
                    let e = delivery::find(&db, expectation).await?;
                    delivery::block(&db, &e, reason).await?;
                    report(&e, "blocked", serde_json::json!({ "note": reason }));
                }
            }
            Ok(())
        })
    }
}
