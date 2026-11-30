// SPDX-License-Identifier: MIT
//! `buckets holder`: put buckets in buckets.

use std::collections::HashMap;

use dialoguer::console::style;
use uuid::Uuid;

use crate::args::{HolderAction, HolderCommand};
use crate::commands::BucketCommand;
use crate::data::holder::{self, BucketRef};
use crate::errors::BucketError;
use crate::postgres_db::get_database;
use crate::utils::runtime::RuntimeManager;

pub struct Holder {
    args: HolderCommand,
}

impl BucketCommand for Holder {
    type Args = HolderCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let json = self.args.shared.json;
        RuntimeManager::block_on(async {
            let db = get_database().await?;
            match &self.args.action {
                HolderAction::Add { holder, members }
                | HolderAction::Remove { holder, members } => {
                    let adding = matches!(self.args.action, HolderAction::Add { .. });
                    let holder = holder::resolve_bucket(&db, holder).await?;
                    let mut refs: Vec<BucketRef> = Vec::new();
                    for m in members {
                        refs.push(holder::resolve_bucket(&db, m).await?);
                    }
                    let changed = if adding {
                        holder::add_members(&db, &holder, &refs).await?
                    } else {
                        holder::remove_members(&db, &holder, &refs).await?
                    };
                    if json {
                        let key = if adding { "added" } else { "removed" };
                        println!(
                            "{}",
                            serde_json::json!({ "holder": holder.name, key: changed })
                        );
                    } else if changed.is_empty() {
                        println!("Nothing changed.");
                    } else {
                        let verb = if adding { "Put in" } else { "Taken out of" };
                        println!(
                            "{} {}: {}",
                            verb,
                            style(&holder.name).cyan(),
                            changed.join(", ")
                        );
                    }
                }
                HolderAction::Kind { holder, kind } => {
                    let bucket = holder::resolve_bucket(&db, holder).await?;
                    holder::set_kind(&db, &bucket, Some(kind)).await?;
                    let kind = kind.trim().to_lowercase();
                    let kind = (kind != "none" && !kind.is_empty()).then_some(kind);
                    if json {
                        println!(
                            "{}",
                            serde_json::json!({ "bucket": bucket.name, "kind": kind })
                        );
                    } else {
                        match kind {
                            Some(k) => println!("{} is a {}", bucket.name, k),
                            None => println!("{} has no kind", bucket.name),
                        }
                    }
                }
                HolderAction::List => {
                    let buckets = holder::repo_buckets(&db).await?;
                    let names: HashMap<Uuid, String> = buckets
                        .iter()
                        .map(|(b, _)| (b.id, b.name.clone()))
                        .collect();
                    let edges: Vec<(Uuid, Uuid)> = holder::all_edges(&db)
                        .await?
                        .into_iter()
                        .filter(|(h, m)| names.contains_key(h) && names.contains_key(m))
                        .collect();
                    let list: Vec<serde_json::Value> = buckets
                        .iter()
                        .map(|(b, kind)| {
                            let holds: Vec<&String> = edges
                                .iter()
                                .filter(|(h, _)| *h == b.id)
                                .filter_map(|(_, m)| names.get(m))
                                .collect();
                            let held_by: Vec<&String> = edges
                                .iter()
                                .filter(|(_, m)| *m == b.id)
                                .filter_map(|(h, _)| names.get(h))
                                .collect();
                            serde_json::json!({
                                "id": b.id.to_string(), "name": b.name, "kind": kind,
                                "holds": holds, "held_by": held_by,
                            })
                        })
                        .collect();
                    if json {
                        println!("{}", serde_json::json!({ "buckets": list }));
                    } else {
                        for item in &list {
                            let name = item["name"].as_str().unwrap_or_default();
                            let kind = item["kind"]
                                .as_str()
                                .map(|k| format!(" ({})", k))
                                .unwrap_or_default();
                            let join = |v: &serde_json::Value| {
                                v.as_array()
                                    .map(|a| {
                                        a.iter()
                                            .filter_map(|x| x.as_str())
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    })
                                    .unwrap_or_default()
                            };
                            let holds = join(&item["holds"]);
                            let held_by = join(&item["held_by"]);
                            println!("{}{}", style(name).bold(), style(kind).dim());
                            if !holds.is_empty() {
                                println!("  holds   {}", holds);
                            }
                            if !held_by.is_empty() {
                                println!("  in      {}", held_by);
                            }
                        }
                    }
                }
            }
            Ok(())
        })
    }
}
