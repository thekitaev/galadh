mod proto;

use crate::proto::galadh::kv_client::KvClient;
use crate::proto::galadh::watch_client::WatchClient;
use crate::proto::galadh::{
    compare, event, request_op, watch_create_request, watch_request, Compare, DeleteRangeRequest,
    PutRequest, RangeRequest, RequestOp, TxnRequest, WatchCreateRequest, WatchRequest,
};

use std::env;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[clap(author, version, about, long_about = None)]
struct Cli {
    /// gRPC endpoint of the galadh server
    #[clap(long, default_value = "http://127.0.0.1:2379")]
    addr: String,
    #[clap(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Get {
        key: String,
        #[clap(long)]
        prefix: bool,
        #[clap(long, default_value_t = 100)]
        limit: usize,
        #[clap(long)]
        keys_only: bool,
        #[clap(long)]
        count_only: bool,
    },
    Put {
        key: String,
        val: String,
    },
    Delete {
        key: String,
        #[clap(long)]
        prefix: bool,
    },
    /// put the value only if the key does not exist (txn under the hood)
    PutIfAbsent { key: String, val: String },
    /// compare-and-set: replace the value only if it currently equals EXPECTED
    Cas {
        key: String,
        expected: String,
        new: String,
    },
    /// watch a key (or prefix) and print events as they arrive;
    /// press Ctrl-C to stop
    Watch {
        key: String,
        #[clap(long)]
        prefix: bool,
        /// print the previous value with every event
        #[clap(long)]
        prev_kv: bool,
        /// filter out put events
        #[clap(long)]
        no_put: bool,
        /// filter out delete events
        #[clap(long)]
        no_delete: bool,
    },
}

/// etcd-style range end for a prefix scan: increment the last byte,
/// carrying over 0xff bytes. A key of all 0xff has no successor,
/// so "\0" (all keys >= key) is used instead.
fn prefix_end(key: &str) -> Vec<u8> {
    let mut end = key.as_bytes().to_vec();
    for i in (0..end.len()).rev() {
        if end[i] < 0xff {
            end[i] += 1;
            return end;
        }
    }
    vec![0]
}

/// TxnRequest: put the value only while the key is absent (version == 0).
fn txn_create_if_absent(key: &str, val: &str) -> TxnRequest {
    TxnRequest {
        compare: vec![Compare {
            result: compare::CompareResult::Equal as i32,
            target: compare::CompareTarget::Version as i32,
            key: key.as_bytes().to_vec(),
            target_union: Some(compare::TargetUnion::Version(0)),
            ..Default::default()
        }],
        success: vec![RequestOp {
            request: Some(request_op::Request::RequestPut(PutRequest {
                key: key.as_bytes().to_vec(),
                value: val.as_bytes().to_vec(),
                ..Default::default()
            })),
        }],
        failure: vec![],
    }
}

/// TxnRequest: replace the value only if it currently equals `expected`.
fn txn_cas(key: &str, expected: &str, new: &str) -> TxnRequest {
    TxnRequest {
        compare: vec![Compare {
            result: compare::CompareResult::Equal as i32,
            target: compare::CompareTarget::Value as i32,
            key: key.as_bytes().to_vec(),
            target_union: Some(compare::TargetUnion::Value(expected.as_bytes().to_vec())),
            ..Default::default()
        }],
        success: vec![RequestOp {
            request: Some(request_op::Request::RequestPut(PutRequest {
                key: key.as_bytes().to_vec(),
                value: new.as_bytes().to_vec(),
                ..Default::default()
            })),
        }],
        failure: vec![],
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    if env::var("RUST_LOG").is_err() {
        // safe: single-threaded, before any threads/runtime are spawned
        unsafe { env::set_var("RUST_LOG", "info") }
    }
    env_logger::init();

    let mut client = KvClient::connect(cli.addr.clone()).await?;
    match &cli.command {
        Commands::Get {
            key,
            prefix,
            limit,
            keys_only,
            count_only,
        } => {
            log::debug!("args: key={key}, prefix={prefix}");
            let req = tonic::Request::new(RangeRequest {
                key: key.clone().into_bytes(),
                range_end: if *prefix {
                    prefix_end(key)
                } else {
                    // empty range_end: exact key lookup (etcd semantics)
                    vec![]
                },
                limit: *limit as i64,
                sort_order: 0,
                sort_target: 0,
                keys_only: *keys_only,
                count_only: *count_only,
            });
            let resp = client.range(req).await;
            match resp {
                Ok(res) => {
                    let range_response = res.into_inner();
                    println!("got {} items", range_response.count);
                    for (i, kv) in range_response.kvs.iter().enumerate() {
                        println!(
                            "item: {}\n{}\n{}",
                            i,
                            String::from_utf8(kv.key.clone())?,
                            String::from_utf8(kv.value.clone())?
                        );
                    }
                }
                Err(err) => {
                    log::error!("Err getting key {}: {}", key, err)
                }
            }
        }
        Commands::Put { key, val } => {
            let req = tonic::Request::new(PutRequest {
                key: key.clone().into_bytes(),
                value: val.clone().into_bytes(),
                lease: 0,
                prev_kv: true,
                ignore_value: false,
                ignore_lease: false,
            });
            let response = client.put(req).await;
            match response {
                Ok(res) => {
                    let res = res.into_inner();
                    match res.prev_kv {
                        Some(kv) => println!(
                            "OK, replaced previous value:\n{}",
                            String::from_utf8_lossy(&kv.value)
                        ),
                        None => println!("OK, key created:\n{}\n{}", key, val),
                    }
                }
                Err(err) => {
                    log::error!("Err putting key {}: {}", key, err)
                }
            }
        }
        Commands::PutIfAbsent { key, val } => {
            let req = txn_create_if_absent(key, val);
            match client.txn(tonic::Request::new(req)).await {
                Ok(res) => {
                    if res.into_inner().succeeded {
                        println!("OK, key created:\n{}\n{}", key, val);
                    } else {
                        eprintln!("FAILED: key already exists");
                        std::process::exit(1);
                    }
                }
                Err(err) => {
                    log::error!("Err put-if-absent {}: {}", key, err);
                    std::process::exit(1);
                }
            }
        }
        Commands::Cas {
            key,
            expected,
            new,
        } => {
            let req = txn_cas(key, expected, new);
            match client.txn(tonic::Request::new(req)).await {
                Ok(res) => {
                    if res.into_inner().succeeded {
                        println!("OK, value replaced:\n{} -> {}", expected, new);
                    } else {
                        eprintln!("FAILED: current value does not match {}", expected);
                        std::process::exit(1);
                    }
                }
                Err(err) => {
                    log::error!("Err cas {}: {}", key, err);
                    std::process::exit(1);
                }
            }
        }
        Commands::Watch {
            key,
            prefix,
            prev_kv,
            no_put,
            no_delete,
        } => {
            let mut watch_client = WatchClient::connect(cli.addr.clone()).await?;
            // tonic 0.14: client-side request streams yield plain messages,
            // not Result<Message, Status> like older tonics.
            let (tx, rx) = tokio::sync::mpsc::channel::<WatchRequest>(16);

            let mut filters = Vec::new();
            if *no_put {
                filters.push(watch_create_request::FilterType::Noput as i32);
            }
            if *no_delete {
                filters.push(watch_create_request::FilterType::Nodelete as i32);
            }

            tx.send(WatchRequest {
                request_union: Some(watch_request::RequestUnion::CreateRequest(
                    WatchCreateRequest {
                        key: key.clone().into_bytes(),
                        range_end: if *prefix {
                            prefix_end(key)
                        } else {
                            vec![]
                        },
                        filters,
                        prev_kv: *prev_kv,
                        watch_id: 0,
                    },
                )),
            })
            .await?;

            let mut inbound = watch_client
                .watch(tonic::Request::new(tokio_stream::wrappers::ReceiverStream::new(
                    rx,
                )))
                .await?
                .into_inner();

            // Ctrl-C drops this future, which closes the request stream
            // and tears the whole watch rpc down server-side.
            while let Some(resp) = inbound.message().await? {
                if resp.created {
                    println!("watch created (id {})", resp.watch_id);
                }
                if resp.canceled {
                    println!(
                        "watch {} canceled{}",
                        resp.watch_id,
                        if resp.cancel_reason.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", resp.cancel_reason)
                        }
                    );
                }
                for ev in resp.events {
                    let kv = ev.kv.unwrap_or_default();
                    let k = String::from_utf8_lossy(&kv.key);
                    let v = String::from_utf8_lossy(&kv.value);
                    match event::EventType::try_from(ev.r#type) {
                        Ok(event::EventType::Put) => println!("PUT {k}={v}"),
                        Ok(event::EventType::Delete) => println!("DELETE {k}"),
                        _ => println!("UNKNOWN {k}"),
                    }
                    if let Some(prev) = ev.prev_kv {
                        println!(
                            "  prev: {}={}",
                            String::from_utf8_lossy(&prev.key),
                            String::from_utf8_lossy(&prev.value)
                        );
                    }
                }
            }
        }
        Commands::Delete { key, prefix } => {
            let req = tonic::Request::new(DeleteRangeRequest {
                key: key.clone().into_bytes(),
                range_end: if *prefix {
                    prefix_end(key)
                } else {
                    // empty range_end: delete the single key (etcd semantics)
                    vec![]
                },
                prev_kv: true,
            });
            let response = client.delete_range(req).await;
            match response {
                Ok(res) => {
                    let res = res.into_inner();
                    for kv in res.prev_kvs {
                        println!(
                            "{}\n{}",
                            String::from_utf8(kv.key)?,
                            String::from_utf8(kv.value)?
                        );
                    }
                }
                Err(err) => {
                    log::error!("Err deleting key {}: {}", key, err)
                }
            }
        }
    }

    Ok(())
}
