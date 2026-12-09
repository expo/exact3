//! In-process local HTTP/1.1 + WebSocket server bindings (`tui.serve`, `tui.upgradeWebSocket`)
//! for `exact-tui-stub` (`+net` feature only; 0 bytes in non-net stubs — `LLP 0019.002`).
//!
//! Architecture:
//! - Uniform `Request -> Response` contract with deferred `101 Switching Protocols`
//!   activation: `tui.upgradeWebSocket(req, opts)` returns `{ socket, response }`, and the
//!   WebSocket handshake only executes on the wire if `handler(req)` actually settles with
//!   that `response`.
//! - Secure loopback defaults (`Host` + `Origin` validation) and a listener-wide memory budget.
//! - Per-socket `ingressPolicy: "credit" | "latest-binary"` backpressure so high-rate binary
//!   streams (e.g., camera frames) coalesce in Tokio instead of growing an unbounded JS queue.

#[cfg(feature = "net")]
mod helpers;
#[cfg(feature = "net")]
mod net_rt;

#[cfg(feature = "net")]
mod imp {
    use super::helpers::*;
    use super::net_rt::*;
    use ibex_standalone::cli_host::event_loop::HostEvent;
    use ibex_value::{HeapPtr32, Value as JsValue};
    use ibex_vm::coerce::to_string_val;
    use ibex_vm::host::HostRoot;
    use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom};
    use ibex_vm::{Vm, alloc_external_native_fn, register_named_external_native};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use tokio::sync::{mpsc as tokio_mpsc, oneshot, watch};

    const OP_SERVE: u16 = 1;
    const OP_UPGRADE_WS: u16 = 2;
    const OP_SERVER_STOP: u16 = 3;
    const OP_WS_SEND: u16 = 4;
    const OP_WS_CLOSE: u16 = 5;
    const OP_HANDLER_RESOLVE: u16 = 6;
    const OP_HANDLER_REJECT: u16 = 7;
    const OP_BODY_RESOLVE: u16 = 8;
    const OP_BODY_REJECT: u16 = 9;
    const OP_HEADER_COLLECT: u16 = 10;

    struct ActiveServer {
        reload_gen: u64,
        handler_root: HostRoot,
        shutdown_tx: watch::Sender<bool>,
        budget: Arc<AtomicUsize>,
        max_buffered_bytes: usize,
    }

    struct PendingRequest {
        server_id: u64,
        remote_addr: String,
        ws_key: Option<String>,
        reply_tx: Option<oneshot::Sender<HttpReply>>,
        pending_upgrade: Option<PendingUpgrade>,
        pending_status: u16,
        pending_headers: Vec<(String, String)>,
    }

    struct PendingUpgrade {
        ws_id: u64,
        config: UpgradeConfig,
        latest_slot: Option<Arc<LatestBinarySlot>>,
    }

    struct ActiveSocket {
        server_id: u64,
        socket_root: HostRoot,
        outbound_tx: Option<tokio_mpsc::UnboundedSender<WsOutbound>>,
        outbound_bytes: Option<Arc<AtomicUsize>>,
        max_outbound_bytes: usize,
        latest_slot: Option<Arc<LatestBinarySlot>>,
    }

    struct ServeJsContext {
        runtime: Option<LazyTokioRuntime>,
        event_tx: Sender<ServeEvent>,
        event_rx: Receiver<ServeEvent>,
        wake_tx: Sender<HostEvent>,
        next_server_id: u64,
        next_ws_id: u64,
        next_req_id: Arc<AtomicUsize>,
        active_gen: u64,
        staging: bool,
        servers: HashMap<u64, ActiveServer>,
        pending_reqs: HashMap<u64, PendingRequest>,
        sockets: HashMap<u64, ActiveSocket>,
        r_handler_resolve: usize,
        r_handler_reject: usize,
        r_body_resolve: usize,
        r_body_reject: usize,
        r_header_collect: usize,
        r_server_stop: usize,
        r_ws_send: usize,
        r_ws_close: usize,
        collected_headers: Vec<(String, String)>,
    }

    thread_local! {
        static SERVE_CTX: RefCell<Option<ServeJsContext>> = const { RefCell::new(None) };
    }

    fn bind_fn_with_id(vm: &mut Vm, r_fn: usize, id: u64) -> JsValue {
        let a_bind = vm.roots.atoms.intern("bind");
        let fn_val = vm.root_at(r_fn);
        let bind_fn = get_prop_by_atom(vm, fn_val, a_bind);
        vm.call_value(
            bind_fn,
            fn_val,
            &[JsValue::UNDEFINED, JsValue::from_f64(id as f64)],
        )
        .unwrap_or(JsValue::UNDEFINED)
    }

    fn cleanup_unused_upgrade(vm: &mut Vm, req: &mut PendingRequest) {
        if let Some(upg) = req.pending_upgrade.take() {
            let root = SERVE_CTX.with(|cell| {
                let mut b = cell.borrow_mut();
                b.as_mut()
                    .and_then(|ctx| ctx.sockets.remove(&upg.ws_id))
                    .map(|s| s.socket_root)
            });
            if let Some(r) = root {
                vm.unpin_host_root(r);
            }
        }
    }

    fn reply_error_for_req(vm: &mut Vm, req_id: u64, status: u16, msg: &str) {
        let req_opt = SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            b.as_mut().and_then(|ctx| ctx.pending_reqs.remove(&req_id))
        });
        if let Some(mut req) = req_opt {
            cleanup_unused_upgrade(vm, &mut req);
            if let Some(tx) = req.reply_tx.take() {
                let _ = tx.send(HttpReply::Response {
                    status,
                    headers: vec![("content-type".into(), "text/plain; charset=utf-8".into())],
                    body: msg.as_bytes().to_vec(),
                });
            }
        }
    }

    fn settle_response_value(vm: &mut Vm, req_id: u64, resp_val: JsValue) {
        if !resp_val.is_object() {
            reply_error_for_req(vm, req_id, 500, "Handler must return a Response");
            return;
        }
        let r_resp = vm.push_root(resp_val);

        // Check for deferred WebSocket upgrade sentinel created by `tui.upgradeWebSocket(req)`.
        let a_upg = vm.roots.atoms.intern("__ibex_tui_ws_upgrade_id");
        let upg_val = get_prop_by_atom(vm, vm.root_at(r_resp), a_upg);
        if let Some(ws_id_f) = upg_val.as_f64()
            && ws_id_f > 0.0
        {
            let ws_id = ws_id_f as u64;
            let extra_headers = collect_response_headers(vm, r_resp);
            vm.pop_roots(r_resp);
            let matched = SERVE_CTX.with(|cell| {
                let mut b = cell.borrow_mut();
                let ctx = b.as_mut()?;
                let mut req = ctx.pending_reqs.remove(&req_id)?;
                if req.pending_upgrade.as_ref().map(|u| u.ws_id) == Some(ws_id) {
                    let upg = req.pending_upgrade.take().unwrap();
                    Some((req.reply_tx.take(), Some(upg)))
                } else {
                    Some((req.reply_tx.take(), None))
                }
            });
            if let Some((reply_tx, upg_opt)) = matched {
                match (reply_tx, upg_opt) {
                    (Some(tx), Some(upg)) => {
                        let _ = tx.send(HttpReply::Upgrade {
                            ws_id: upg.ws_id,
                            extra_headers,
                            config: upg.config,
                            latest_slot: upg.latest_slot,
                        });
                    }
                    (Some(tx), None) => {
                        let _ = tx.send(HttpReply::Response {
                            status: 500,
                            headers: vec![(
                                "content-type".into(),
                                "text/plain; charset=utf-8".into(),
                            )],
                            body: b"Mismatched WebSocket upgrade response".to_vec(),
                        });
                    }
                    (None, _) => {}
                }
            }
            return;
        }

        // Standard HTTP Response: read status, headers, and body via `resp.arrayBuffer()`.
        let a_status = vm.roots.atoms.intern("status");
        let status = get_prop_by_atom(vm, vm.root_at(r_resp), a_status)
            .as_f64()
            .filter(|n| n.is_finite() && (100.0..=599.0).contains(n))
            .map(|n| n as u16)
            .unwrap_or(200);
        let headers = collect_response_headers(vm, r_resp);

        // Discard any unused upgrade if handler called upgradeWebSocket() but returned a normal Response.
        let unused_root = SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            let ctx = b.as_mut()?;
            let req = ctx.pending_reqs.get_mut(&req_id)?;
            req.pending_status = status;
            req.pending_headers = headers;
            let upg = req.pending_upgrade.take()?;
            ctx.sockets.remove(&upg.ws_id).map(|s| s.socket_root)
        });
        if let Some(root) = unused_root {
            vm.unpin_host_root(root);
        }

        // Call `resp.arrayBuffer()` to extract body asynchronously.
        let a_ab = vm.roots.atoms.intern("arrayBuffer");
        let ab_fn = get_prop_by_atom(vm, vm.root_at(r_resp), a_ab);
        if ab_fn.is_object() {
            let r_ab_fn = vm.push_root(ab_fn);
            match vm.call_value(vm.root_at(r_ab_fn), vm.root_at(r_resp), &[]) {
                Ok(prom) if prom.is_object() => {
                    let r_prom = vm.push_root(prom);
                    let a_then = vm.roots.atoms.intern("then");
                    let then_fn = get_prop_by_atom(vm, vm.root_at(r_prom), a_then);
                    if then_fn.is_object() {
                        let (r_ok_fn, r_err_fn) = SERVE_CTX.with(|cell| {
                            let b = cell.borrow();
                            let ctx = b.as_ref().unwrap();
                            (ctx.r_body_resolve, ctx.r_body_reject)
                        });
                        let r_then = vm.push_root(then_fn);
                        let bound_ok = bind_fn_with_id(vm, r_ok_fn, req_id);
                        let r_ok = vm.push_root(bound_ok);
                        let bound_err = bind_fn_with_id(vm, r_err_fn, req_id);
                        let r_err = vm.push_root(bound_err);
                        let _ = vm.call_value(
                            vm.root_at(r_then),
                            vm.root_at(r_prom),
                            &[vm.root_at(r_ok), vm.root_at(r_err)],
                        );
                        vm.pop_roots(r_resp);
                        return;
                    }
                    vm.pop_roots(r_prom);
                }
                _ => {}
            }
        }
        vm.pop_roots(r_resp);

        // Fallback if Response had no `arrayBuffer()` method: send empty body.
        let req_opt = SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            b.as_mut().and_then(|ctx| ctx.pending_reqs.remove(&req_id))
        });
        if let Some(mut req) = req_opt
            && let Some(tx) = req.reply_tx.take()
        {
            let _ = tx.send(HttpReply::Response {
                status: req.pending_status,
                headers: std::mem::take(&mut req.pending_headers),
                body: Vec::new(),
            });
        }
    }

    fn collect_response_headers(vm: &mut Vm, r_resp: usize) -> Vec<(String, String)> {
        let a_headers = vm.roots.atoms.intern("headers");
        let hdrs_val = get_prop_by_atom(vm, vm.root_at(r_resp), a_headers);
        if !hdrs_val.is_object() {
            return Vec::new();
        }
        let r_hdrs = vm.push_root(hdrs_val);
        let a_foreach = vm.roots.atoms.intern("forEach");
        let fe_fn = get_prop_by_atom(vm, vm.root_at(r_hdrs), a_foreach);
        if fe_fn.is_object() {
            let r_fe = vm.push_root(fe_fn);
            let r_cb = SERVE_CTX.with(|cell| {
                let mut b = cell.borrow_mut();
                let ctx = b.as_mut().unwrap();
                ctx.collected_headers.clear();
                ctx.r_header_collect
            });
            let cb_val = vm.root_at(r_cb);
            let _ = vm.call_value(vm.root_at(r_fe), vm.root_at(r_hdrs), &[cb_val]);
        }
        vm.pop_roots(r_hdrs);
        SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            b.as_mut()
                .map(|ctx| std::mem::take(&mut ctx.collected_headers))
                .unwrap_or_default()
        })
    }

    fn dispatch_serve_native(
        vm: &mut Vm,
        this: JsValue,
        args: &[JsValue],
        op: u16,
    ) -> Result<JsValue, JsValue> {
        match op {
            OP_SERVE => handle_op_serve(vm, args),
            OP_UPGRADE_WS => handle_op_upgrade_ws(vm, args),
            OP_SERVER_STOP => {
                let a_id = vm.roots.atoms.intern("__id");
                let server_id = get_prop_by_atom(vm, this, a_id).as_f64().unwrap_or(0.0) as u64;
                stop_server(vm, server_id);
                Ok(JsValue::UNDEFINED)
            }
            OP_WS_SEND => handle_op_ws_send(vm, this, args),
            OP_WS_CLOSE => handle_op_ws_close(vm, this, args),
            OP_HANDLER_RESOLVE => {
                let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
                let resp_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
                settle_response_value(vm, req_id, resp_val);
                Ok(JsValue::UNDEFINED)
            }
            OP_HANDLER_REJECT => {
                let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
                let err_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
                let msg = to_string_val(vm, err_val).unwrap_or_else(|_| "Handler rejected".into());
                reply_error_for_req(vm, req_id, 500, &msg);
                Ok(JsValue::UNDEFINED)
            }
            OP_BODY_RESOLVE => {
                let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
                let ab_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
                let body = read_bytes_val(vm, ab_val).unwrap_or_default();
                let req_opt = SERVE_CTX.with(|cell| {
                    let mut b = cell.borrow_mut();
                    b.as_mut().and_then(|ctx| ctx.pending_reqs.remove(&req_id))
                });
                if let Some(mut req) = req_opt
                    && let Some(tx) = req.reply_tx.take()
                {
                    let _ = tx.send(HttpReply::Response {
                        status: req.pending_status,
                        headers: std::mem::take(&mut req.pending_headers),
                        body,
                    });
                }
                Ok(JsValue::UNDEFINED)
            }
            OP_BODY_REJECT => {
                let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
                reply_error_for_req(vm, req_id, 500, "Failed reading response body");
                Ok(JsValue::UNDEFINED)
            }
            OP_HEADER_COLLECT => {
                // `Headers.forEach` invokes `cb(value, key)`.
                let val = args.first().copied().unwrap_or(JsValue::UNDEFINED);
                let key = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
                if let (Ok(k), Ok(v)) = (to_string_val(vm, key), to_string_val(vm, val)) {
                    SERVE_CTX.with(|cell| {
                        if let Some(ctx) = cell.borrow_mut().as_mut() {
                            ctx.collected_headers.push((k, v));
                        }
                    });
                }
                Ok(JsValue::UNDEFINED)
            }
            _ => Err(make_err(vm, "unknown tui.serve native op")),
        }
    }

    fn handle_op_serve(vm: &mut Vm, args: &[JsValue]) -> Result<JsValue, JsValue> {
        let staging = SERVE_CTX.with(|cell| cell.borrow().as_ref().is_some_and(|c| c.staging));
        if staging {
            return Err(make_err(
                vm,
                "tui.serve() cannot bind sockets during hot-reload staging",
            ));
        }

        // Accept either `tui.serve(handler)` or `tui.serve(opts, handler)`.
        let (opts, handler) = if args.len() == 1 {
            (JsValue::UNDEFINED, args[0])
        } else {
            (
                args.first().copied().unwrap_or(JsValue::UNDEFINED),
                args.get(1).copied().unwrap_or(JsValue::UNDEFINED),
            )
        };
        if !handler.is_object() {
            return Err(make_err(vm, "tui.serve requires a fetch handler function"));
        }

        let r_opts = vm.push_root(opts);
        let r_handler = vm.push_root(handler);

        let hostname = opt_str_prop(vm, vm.root_at(r_opts), "hostname")?
            .or(opt_str_prop(vm, vm.root_at(r_opts), "host")?)
            .unwrap_or_else(|| "127.0.0.1".to_string());
        let port = opt_usize_prop(vm, vm.root_at(r_opts), "port").unwrap_or(0) as u16;
        let allow_any_origin =
            opt_bool_prop(vm, vm.root_at(r_opts), "allowAnyOrigin").unwrap_or(false);
        let extra_origins = opt_str_array_prop(vm, vm.root_at(r_opts), "allowedOrigins")?;
        let extra_hosts = opt_str_array_prop(vm, vm.root_at(r_opts), "allowedHosts")?;
        let max_connections = opt_usize_prop(vm, vm.root_at(r_opts), "maxConnections")
            .unwrap_or(DEFAULT_MAX_CONNECTIONS);
        let max_req_body_bytes = opt_usize_prop(vm, vm.root_at(r_opts), "maxRequestBodyBytes")
            .unwrap_or(DEFAULT_MAX_REQ_BODY_BYTES);
        let max_buffered_bytes = opt_usize_prop(vm, vm.root_at(r_opts), "maxBufferedBytes")
            .unwrap_or(DEFAULT_MAX_BUFFERED_BYTES);

        let a_on_listen = vm.roots.atoms.intern("onListen");
        let on_listen = if vm.root_at(r_opts).is_object() {
            get_prop_by_atom(vm, vm.root_at(r_opts), a_on_listen)
        } else {
            JsValue::UNDEFINED
        };
        let r_on_listen = vm.push_root(on_listen);

        let std_listener = std::net::TcpListener::bind((hostname.as_str(), port)).map_err(|e| {
            vm.pop_roots(r_opts);
            make_err(vm, &format!("tui.serve bind {hostname}:{port} failed: {e}"))
        })?;
        std_listener.set_nonblocking(true).map_err(|e| {
            vm.pop_roots(r_opts);
            make_err(vm, &format!("tui.serve set_nonblocking failed: {e}"))
        })?;
        let bound_addr = std_listener.local_addr().map_err(|e| {
            vm.pop_roots(r_opts);
            make_err(vm, &format!("tui.serve local_addr failed: {e}"))
        })?;
        let actual_port = bound_addr.port();
        let url_host = if hostname.contains(':') && !hostname.starts_with('[') {
            format!("[{hostname}]")
        } else {
            hostname.clone()
        };
        let scheme_host = format!("http://{url_host}:{actual_port}");
        let url = format!("{scheme_host}/");

        let security = Arc::new(build_security_policy(
            &hostname,
            bound_addr,
            allow_any_origin,
            &extra_origins,
            &extra_hosts,
        ));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let handler_val = vm.root_at(r_handler);
        let handler_root = vm.pin_host_root(handler_val, 0);

        let start_res: Result<(u64, usize), String> = SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            let ctx = b
                .as_mut()
                .ok_or_else(|| "tui.serve context not initialized".to_string())?;
            if ctx.runtime.is_none() {
                ctx.runtime = Some(LazyTokioRuntime::spawn()?);
            }
            let server_id = ctx.next_server_id;
            ctx.next_server_id += 1;
            let budget = Arc::new(AtomicUsize::new(0));
            let cmd = StartListenerCmd {
                server_id,
                std_listener,
                scheme_host,
                security,
                max_connections,
                max_req_body_bytes,
                budget: budget.clone(),
                max_buffered_bytes,
                shutdown_rx,
                event_tx: ctx.event_tx.clone(),
                wake_tx: ctx.wake_tx.clone(),
                next_req_id: ctx.next_req_id.clone(),
            };
            ctx.runtime
                .as_ref()
                .unwrap()
                .cmd_tx
                .send(RuntimeCmd::StartListener(cmd))
                .map_err(|_| "tui-serve-io runtime stopped".to_string())?;
            ctx.servers.insert(
                server_id,
                ActiveServer {
                    reload_gen: ctx.active_gen,
                    handler_root,
                    shutdown_tx,
                    budget,
                    max_buffered_bytes,
                },
            );
            Ok((server_id, ctx.r_server_stop))
        });

        let (server_id, r_stop_fn) = match start_res {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(r_opts);
                return Err(make_err(vm, &e));
            }
        };

        // Build JS `TuiServer` handle object `{ hostname, port, url, stop() }`.
        let proto = vm.roots.intrinsics.object_proto;
        let obj = alloc_object_with_proto(vm, proto, 5)
            .map_err(|_| make_err(vm, "OOM allocating TuiServer"))?;
        let r_srv = vm.push_root(JsValue::from_object(obj));
        set_prop(vm, r_srv, "__id", JsValue::from_f64(server_id as f64))?;
        let host_js = alloc_str(vm, &hostname)?;
        set_prop(vm, r_srv, "hostname", host_js)?;
        set_prop(vm, r_srv, "port", JsValue::from_f64(f64::from(actual_port)))?;
        let url_js = alloc_str(vm, &url)?;
        set_prop(vm, r_srv, "url", url_js)?;
        let stop_fn = vm.root_at(r_stop_fn);
        set_prop(vm, r_srv, "stop", stop_fn)?;

        // Fire optional `onListen({ hostname, port, url })`.
        let on_listen_live = vm.root_at(r_on_listen);
        if on_listen_live.is_object() {
            let info = alloc_object_with_proto(vm, proto, 3)
                .map_err(|_| make_err(vm, "OOM allocating onListen info"))?;
            let r_info = vm.push_root(JsValue::from_object(info));
            let h2 = alloc_str(vm, &hostname)?;
            set_prop(vm, r_info, "hostname", h2)?;
            set_prop(
                vm,
                r_info,
                "port",
                JsValue::from_f64(f64::from(actual_port)),
            )?;
            let u2 = alloc_str(vm, &url)?;
            set_prop(vm, r_info, "url", u2)?;
            let info_v = vm.root_at(r_info);
            let _ = vm.call_value(vm.root_at(r_on_listen), JsValue::UNDEFINED, &[info_v]);
            vm.pop_roots(r_info);
        }

        let out = vm.root_at(r_srv);
        vm.pop_roots(r_opts);
        Ok(out)
    }

    fn handle_op_upgrade_ws(vm: &mut Vm, args: &[JsValue]) -> Result<JsValue, JsValue> {
        let req_val = args.first().copied().unwrap_or(JsValue::UNDEFINED);
        let opts_val = args.get(1).copied().unwrap_or(JsValue::UNDEFINED);
        if !req_val.is_object() {
            return Err(make_err(vm, "tui.upgradeWebSocket requires a Request"));
        }
        let r_req = vm.push_root(req_val);
        let r_opts = vm.push_root(opts_val);

        let a_req_id = vm.roots.atoms.intern("__ibex_tui_req_id");
        let req_id = get_prop_by_atom(vm, vm.root_at(r_req), a_req_id)
            .as_f64()
            .filter(|n| *n > 0.0)
            .map(|n| n as u64)
            .ok_or_else(|| {
                vm.pop_roots(r_req);
                make_err(
                    vm,
                    "tui.upgradeWebSocket: request did not originate from tui.serve",
                )
            })?;

        let policy_str = opt_str_prop(vm, vm.root_at(r_opts), "ingressPolicy")?;
        let ingress_policy = match policy_str.as_deref() {
            None | Some("credit") => IngressPolicy::Credit,
            Some("latest-binary") => IngressPolicy::LatestBinary,
            Some(other) => {
                vm.pop_roots(r_req);
                return Err(make_err(
                    vm,
                    &format!(
                        "invalid ingressPolicy `{other}` (expected \"credit\" or \"latest-binary\")"
                    ),
                ));
            }
        };
        let max_pending = opt_usize_prop(vm, vm.root_at(r_opts), "maxPending")
            .unwrap_or(DEFAULT_MAX_PENDING_MSGS);
        let max_payload_length = opt_usize_prop(vm, vm.root_at(r_opts), "maxPayloadLength")
            .unwrap_or(DEFAULT_MAX_WS_PAYLOAD);
        let max_outbound_bytes = opt_usize_prop(vm, vm.root_at(r_opts), "maxOutboundBytes")
            .unwrap_or(DEFAULT_MAX_WS_OUTBOUND);

        let config = UpgradeConfig {
            ingress_policy,
            max_pending,
            max_payload_length,
            max_outbound_bytes,
        };

        struct UpgradePrep {
            ws_id: u64,
            server_id: u64,
            remote_addr: String,
            latest_slot: Option<Arc<LatestBinarySlot>>,
            r_ws_send: usize,
            r_ws_close: usize,
        }

        // Validate that this request actually carries RFC 6455 WebSocket upgrade headers.
        let prep: Result<UpgradePrep, String> = SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            let ctx = b
                .as_mut()
                .ok_or_else(|| "tui.serve context unavailable".to_string())?;
            let req = ctx
                .pending_reqs
                .get(&req_id)
                .ok_or_else(|| "request is no longer pending".to_string())?;
            if req.ws_key.is_none() {
                return Err("request is not a valid RFC 6455 WebSocket upgrade".to_string());
            }
            if req.pending_upgrade.is_some() {
                return Err("upgradeWebSocket already called for this request".to_string());
            }
            let server_id = req.server_id;
            let remote_addr = req.remote_addr.clone();
            let (budget, max_buf) = ctx
                .servers
                .get(&server_id)
                .map(|s| (s.budget.clone(), s.max_buffered_bytes))
                .ok_or_else(|| "server was stopped".to_string())?;
            let latest_slot = (ingress_policy == IngressPolicy::LatestBinary)
                .then(|| Arc::new(LatestBinarySlot::new(budget, max_buf)));
            let ws_id = ctx.next_ws_id;
            ctx.next_ws_id += 1;
            Ok(UpgradePrep {
                ws_id,
                server_id,
                remote_addr,
                latest_slot,
                r_ws_send: ctx.r_ws_send,
                r_ws_close: ctx.r_ws_close,
            })
        });

        let UpgradePrep {
            ws_id,
            server_id,
            remote_addr,
            latest_slot,
            r_ws_send,
            r_ws_close,
        } = match prep {
            Ok(v) => v,
            Err(e) => {
                vm.pop_roots(r_req);
                return Err(make_err(vm, &e));
            }
        };

        // Construct JS `TuiServerWebSocket` object.
        let proto = vm.roots.intrinsics.object_proto;
        let sock = alloc_object_with_proto(vm, proto, 9)
            .map_err(|_| make_err(vm, "OOM allocating server WebSocket"))?;
        let r_sock = vm.push_root(JsValue::from_object(sock));
        set_prop(vm, r_sock, "__ws_id", JsValue::from_f64(ws_id as f64))?;
        set_prop(vm, r_sock, "readyState", JsValue::from_f64(0.0))?;
        let ra_js = alloc_str(vm, &remote_addr)?;
        set_prop(vm, r_sock, "remoteAddress", ra_js)?;
        set_prop(vm, r_sock, "onopen", JsValue::NULL)?;
        set_prop(vm, r_sock, "onmessage", JsValue::NULL)?;
        set_prop(vm, r_sock, "onclose", JsValue::NULL)?;
        set_prop(vm, r_sock, "onerror", JsValue::NULL)?;
        let send_fn = vm.root_at(r_ws_send);
        set_prop(vm, r_sock, "send", send_fn)?;
        let close_fn = vm.root_at(r_ws_close);
        set_prop(vm, r_sock, "close", close_fn)?;

        // Construct sentinel `Response` tagged with `__ibex_tui_ws_upgrade_id = ws_id`.
        let resp_ctor = vm.get_global("Response");
        let resp_val = if resp_ctor.is_object() {
            construct_via_reflect(vm, resp_ctor, &[JsValue::NULL])?
        } else {
            let fallback = alloc_object_with_proto(vm, proto, 2)
                .map_err(|_| make_err(vm, "OOM allocating upgrade Response"))?;
            JsValue::from_object(fallback)
        };
        let r_resp = vm.push_root(resp_val);
        set_prop(
            vm,
            r_resp,
            "__ibex_tui_ws_upgrade_id",
            JsValue::from_f64(ws_id as f64),
        )?;

        // Pin socket and register pending upgrade (deferred until handler returns `response`).
        let socket_root = vm.pin_host_root(vm.root_at(r_sock), 0);
        SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            if let Some(ctx) = b.as_mut() {
                if let Some(req) = ctx.pending_reqs.get_mut(&req_id) {
                    req.pending_upgrade = Some(PendingUpgrade {
                        ws_id,
                        config: config.clone(),
                        latest_slot: latest_slot.clone(),
                    });
                }
                ctx.sockets.insert(
                    ws_id,
                    ActiveSocket {
                        server_id,
                        socket_root,
                        outbound_tx: None,
                        outbound_bytes: None,
                        max_outbound_bytes: config.max_outbound_bytes,
                        latest_slot,
                    },
                );
            }
        });

        let pair = alloc_object_with_proto(vm, proto, 2)
            .map_err(|_| make_err(vm, "OOM allocating upgrade result"))?;
        let r_pair = vm.push_root(JsValue::from_object(pair));
        let sock_live = vm.root_at(r_sock);
        set_prop(vm, r_pair, "socket", sock_live)?;
        let resp_live = vm.root_at(r_resp);
        set_prop(vm, r_pair, "response", resp_live)?;

        let out = vm.root_at(r_pair);
        vm.pop_roots(r_req);
        Ok(out)
    }

    fn handle_op_ws_send(vm: &mut Vm, this: JsValue, args: &[JsValue]) -> Result<JsValue, JsValue> {
        let a_id = vm.roots.atoms.intern("__ws_id");
        let ws_id = get_prop_by_atom(vm, this, a_id).as_f64().unwrap_or(0.0) as u64;
        let data = args.first().copied().unwrap_or(JsValue::UNDEFINED);
        let msg = if let Some(bytes) = read_bytes_val(vm, data) {
            WsOutbound::Binary(bytes)
        } else {
            WsOutbound::Text(to_string_val(vm, data)?)
        };
        let payload_len = match &msg {
            WsOutbound::Text(s) => s.len(),
            WsOutbound::Binary(b) => b.len(),
            WsOutbound::Close(_, _) => 0,
        };
        SERVE_CTX.with(|cell| {
            let b = cell.borrow();
            if let Some(ctx) = b.as_ref()
                && let Some(sock) = ctx.sockets.get(&ws_id)
                && let (Some(tx), Some(counter)) = (&sock.outbound_tx, &sock.outbound_bytes)
            {
                let cur = counter.load(Ordering::Relaxed);
                if cur.saturating_add(payload_len) <= sock.max_outbound_bytes {
                    counter.fetch_add(payload_len, Ordering::AcqRel);
                    let _ = tx.send(msg);
                }
            }
        });
        Ok(JsValue::UNDEFINED)
    }

    fn handle_op_ws_close(
        vm: &mut Vm,
        this: JsValue,
        args: &[JsValue],
    ) -> Result<JsValue, JsValue> {
        let a_id = vm.roots.atoms.intern("__ws_id");
        let ws_id = get_prop_by_atom(vm, this, a_id).as_f64().unwrap_or(0.0) as u64;
        let code = args
            .first()
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite() && (1000.0..=4999.0).contains(n))
            .map(|n| n as u16)
            .unwrap_or(1000);
        let reason = match args.get(1).copied() {
            Some(v) if !v.is_undefined() && !v.is_null() => to_string_val(vm, v)?,
            _ => String::new(),
        };
        SERVE_CTX.with(|cell| {
            let b = cell.borrow();
            if let Some(ctx) = b.as_ref()
                && let Some(sock) = ctx.sockets.get(&ws_id)
                && let Some(ref tx) = sock.outbound_tx
            {
                let _ = tx.send(WsOutbound::Close(code, reason));
            }
        });
        Ok(JsValue::UNDEFINED)
    }

    fn stop_server(vm: &mut Vm, server_id: u64) {
        let (srv_opt, sock_roots) = SERVE_CTX.with(|cell| {
            let mut b = cell.borrow_mut();
            let Some(ctx) = b.as_mut() else {
                return (None, Vec::new());
            };
            let srv = ctx.servers.remove(&server_id);
            let mut roots = Vec::new();
            let ws_ids: Vec<u64> = ctx
                .sockets
                .iter()
                .filter(|(_, s)| s.server_id == server_id)
                .map(|(id, _)| *id)
                .collect();
            for id in ws_ids {
                if let Some(s) = ctx.sockets.remove(&id) {
                    if let Some(tx) = s.outbound_tx {
                        let _ = tx.send(WsOutbound::Close(1001, "server stopped".into()));
                    }
                    roots.push(s.socket_root);
                }
            }
            let req_ids: Vec<u64> = ctx
                .pending_reqs
                .iter()
                .filter(|(_, r)| r.server_id == server_id)
                .map(|(id, _)| *id)
                .collect();
            for id in req_ids {
                ctx.pending_reqs.remove(&id);
            }
            (srv, roots)
        });
        if let Some(srv) = srv_opt {
            let _ = srv.shutdown_tx.send(true);
            vm.unpin_host_root(srv.handler_root);
        }
        for r in sock_roots {
            vm.unpin_host_root(r);
        }
    }

    fn build_js_request(
        vm: &mut Vm,
        req_id: u64,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<JsValue, JsValue> {
        let req_ctor = vm.get_global("Request");
        let proto = vm.roots.intrinsics.object_proto;
        let url_js = alloc_str(vm, url)?;
        let r_url = vm.push_root(url_js);

        let init = alloc_object_with_proto(vm, proto, 4)
            .map_err(|_| make_err(vm, "OOM allocating RequestInit"))?;
        let r_init = vm.push_root(JsValue::from_object(init));
        let method_js = alloc_str(vm, method)?;
        set_prop(vm, r_init, "method", method_js)?;

        let hdr_cap = headers.len().clamp(1, u16::MAX as usize) as u16;
        let hdr_obj = alloc_object_with_proto(vm, proto, hdr_cap)
            .map_err(|_| make_err(vm, "OOM allocating request headers"))?;
        let r_hdrs = vm.push_root(JsValue::from_object(hdr_obj));
        for (k, v) in headers {
            let v_js = alloc_str(vm, v)?;
            set_prop(vm, r_hdrs, k, v_js)?;
        }
        let hdrs_live = vm.root_at(r_hdrs);
        set_prop(vm, r_init, "headers", hdrs_live)?;

        if !body.is_empty() && !matches!(method, "GET" | "HEAD") {
            let ta = alloc_u8_array(vm, body)?;
            set_prop(vm, r_init, "body", ta)?;
        }

        let req_val = if req_ctor.is_object() {
            let u = vm.root_at(r_url);
            let i = vm.root_at(r_init);
            construct_via_reflect(vm, req_ctor, &[u, i])?
        } else {
            let fallback = alloc_object_with_proto(vm, proto, 4)
                .map_err(|_| make_err(vm, "OOM allocating Request"))?;
            let r_fb = vm.push_root(JsValue::from_object(fallback));
            let u = vm.root_at(r_url);
            set_prop(vm, r_fb, "url", u)?;
            let m = alloc_str(vm, method)?;
            set_prop(vm, r_fb, "method", m)?;
            let h = vm.root_at(r_hdrs);
            set_prop(vm, r_fb, "headers", h)?;
            let out = vm.root_at(r_fb);
            vm.pop_roots(r_fb);
            out
        };
        let r_req = vm.push_root(req_val);
        set_prop(
            vm,
            r_req,
            "__ibex_tui_req_id",
            JsValue::from_f64(req_id as f64),
        )?;
        let out = vm.root_at(r_req);
        vm.pop_roots(r_url);
        Ok(out)
    }

    fn invoke_ws_callback(
        vm: &mut Vm,
        ws_id: u64,
        prop: &str,
        arg: Option<JsValue>,
        captured_logs: &Arc<Mutex<Vec<(bool, String)>>>,
    ) {
        let sock_val = SERVE_CTX.with(|cell| {
            let b = cell.borrow();
            let ctx = b.as_ref()?;
            let sock = ctx.sockets.get(&ws_id)?;
            vm.read_host_root(&sock.socket_root)
        });
        let Some(sock_val) = sock_val else {
            return;
        };
        let r_sock = vm.push_root(sock_val);
        let r_arg = arg.map(|a| vm.push_root(a));
        let atom = vm.roots.atoms.intern(prop);
        let cb = get_prop_by_atom(vm, vm.root_at(r_sock), atom);
        if cb.is_object() {
            let r_cb = vm.push_root(cb);
            let res = match r_arg {
                Some(ra) => {
                    let a = vm.root_at(ra);
                    vm.call_value(vm.root_at(r_cb), vm.root_at(r_sock), &[a])
                }
                None => vm.call_value(vm.root_at(r_cb), vm.root_at(r_sock), &[]),
            };
            if let Err(exc) = res {
                let msg = vm.inspect_thrown(exc).format_with_stack();
                captured_logs
                    .lock()
                    .unwrap()
                    .push((true, format!("tui.serve ws {prop} error: {msg}\n")));
            }
        }
        vm.pop_roots(r_sock);
    }

    fn set_ws_ready_state(vm: &mut Vm, ws_id: u64, state: f64) {
        let sock_val = SERVE_CTX.with(|cell| {
            let b = cell.borrow();
            let ctx = b.as_ref()?;
            let sock = ctx.sockets.get(&ws_id)?;
            vm.read_host_root(&sock.socket_root)
        });
        if let Some(sv) = sock_val {
            let r_s = vm.push_root(sv);
            let _ = set_prop(vm, r_s, "readyState", JsValue::from_f64(state));
            vm.pop_roots(r_s);
        }
    }

    /// Install `tui.serve` and `tui.upgradeWebSocket` onto `globalThis.tui`.
    pub fn install_serve_tui_api(vm: &mut Vm, wake_tx: Sender<HostEvent>) -> Result<(), String> {
        let mod_id = register_named_external_native(vm, "exact_tui_serve", dispatch_serve_native);

        let f_serve = alloc_external_native_fn(vm, "serve", mod_id, OP_SERVE)
            .map_err(|_| "OOM allocating tui.serve".to_string())?;
        let r_serve = vm.push_root(JsValue::from_object(f_serve));
        let f_upgrade = alloc_external_native_fn(vm, "upgradeWebSocket", mod_id, OP_UPGRADE_WS)
            .map_err(|_| "OOM allocating tui.upgradeWebSocket".to_string())?;
        let r_upgrade = vm.push_root(JsValue::from_object(f_upgrade));

        let f_stop = alloc_external_native_fn(vm, "stop", mod_id, OP_SERVER_STOP)
            .map_err(|_| "OOM allocating server.stop".to_string())?;
        let r_server_stop = vm.push_root(JsValue::from_object(f_stop));
        let f_ws_send = alloc_external_native_fn(vm, "send", mod_id, OP_WS_SEND)
            .map_err(|_| "OOM allocating ws.send".to_string())?;
        let r_ws_send = vm.push_root(JsValue::from_object(f_ws_send));
        let f_ws_close = alloc_external_native_fn(vm, "close", mod_id, OP_WS_CLOSE)
            .map_err(|_| "OOM allocating ws.close".to_string())?;
        let r_ws_close = vm.push_root(JsValue::from_object(f_ws_close));

        let f_h_res = alloc_external_native_fn(vm, "serveResolve", mod_id, OP_HANDLER_RESOLVE)
            .map_err(|_| "OOM".to_string())?;
        let r_handler_resolve = vm.push_root(JsValue::from_object(f_h_res));
        let f_h_rej = alloc_external_native_fn(vm, "serveReject", mod_id, OP_HANDLER_REJECT)
            .map_err(|_| "OOM".to_string())?;
        let r_handler_reject = vm.push_root(JsValue::from_object(f_h_rej));
        let f_b_res = alloc_external_native_fn(vm, "bodyResolve", mod_id, OP_BODY_RESOLVE)
            .map_err(|_| "OOM".to_string())?;
        let r_body_resolve = vm.push_root(JsValue::from_object(f_b_res));
        let f_b_rej = alloc_external_native_fn(vm, "bodyReject", mod_id, OP_BODY_REJECT)
            .map_err(|_| "OOM".to_string())?;
        let r_body_reject = vm.push_root(JsValue::from_object(f_b_rej));
        let f_hdr = alloc_external_native_fn(vm, "hdrCollect", mod_id, OP_HEADER_COLLECT)
            .map_err(|_| "OOM".to_string())?;
        let r_header_collect = vm.push_root(JsValue::from_object(f_hdr));

        let tui_val = vm.get_global("tui");
        let tui_ptr: HeapPtr32 = tui_val
            .as_ptr()
            .ok_or_else(|| "globalThis.tui missing before install_serve_tui_api".to_string())?;
        let r_tui = vm.push_root(JsValue::from_object(tui_ptr));
        let serve_v = vm.root_at(r_serve);
        set_prop(vm, r_tui, "serve", serve_v)
            .map_err(|_| "failed setting tui.serve".to_string())?;
        let upg_v = vm.root_at(r_upgrade);
        set_prop(vm, r_tui, "upgradeWebSocket", upg_v)
            .map_err(|_| "failed setting tui.upgradeWebSocket".to_string())?;
        vm.pop_roots(r_tui);

        let (event_tx, event_rx) = mpsc::channel();
        SERVE_CTX.with(|cell| {
            *cell.borrow_mut() = Some(ServeJsContext {
                runtime: None,
                event_tx,
                event_rx,
                wake_tx,
                next_server_id: 1,
                next_ws_id: 1,
                next_req_id: Arc::new(AtomicUsize::new(0)),
                active_gen: 0,
                staging: false,
                servers: HashMap::new(),
                pending_reqs: HashMap::new(),
                sockets: HashMap::new(),
                r_handler_resolve,
                r_handler_reject,
                r_body_resolve,
                r_body_reject,
                r_header_collect,
                r_server_stop,
                r_ws_send,
                r_ws_close,
                collected_headers: Vec::new(),
            });
        });
        Ok(())
    }

    /// Drain all queued HTTP requests and WebSocket events on the JS worker thread.
    /// Returns `true` if any work was dispatched.
    pub fn drain_serve_events(
        vm: &mut Vm,
        captured_logs: &Arc<Mutex<Vec<(bool, String)>>>,
    ) -> bool {
        let mut events = Vec::new();
        SERVE_CTX.with(|cell| {
            if let Some(ctx) = cell.borrow().as_ref() {
                while let Ok(ev) = ctx.event_rx.try_recv() {
                    events.push(ev);
                }
            }
        });
        if events.is_empty() {
            return false;
        }

        for ev in events {
            match ev {
                ServeEvent::HttpRequest {
                    server_id,
                    req_id,
                    method,
                    url,
                    headers,
                    body,
                    _body_guard,
                    remote_addr,
                    ws_key,
                    reply_tx,
                } => {
                    let handler_val = SERVE_CTX.with(|cell| {
                        let mut b = cell.borrow_mut();
                        let ctx = b.as_mut()?;
                        let srv = ctx.servers.get(&server_id)?;
                        let h = vm.read_host_root(&srv.handler_root)?;
                        ctx.pending_reqs.insert(
                            req_id,
                            PendingRequest {
                                server_id,
                                remote_addr,
                                ws_key,
                                reply_tx: Some(reply_tx),
                                pending_upgrade: None,
                                pending_status: 200,
                                pending_headers: Vec::new(),
                            },
                        );
                        Some(h)
                    });
                    let Some(handler_val) = handler_val else {
                        continue;
                    };
                    let r_h = vm.push_root(handler_val);
                    let req_js = match build_js_request(vm, req_id, &method, &url, &headers, body) {
                        Ok(v) => v,
                        Err(_) => {
                            vm.pop_roots(r_h);
                            reply_error_for_req(vm, req_id, 500, "Failed constructing Request");
                            continue;
                        }
                    };
                    let r_req = vm.push_root(req_js);
                    let call_res =
                        vm.call_value(vm.root_at(r_h), JsValue::UNDEFINED, &[vm.root_at(r_req)]);
                    vm.pop_roots(r_h);

                    match call_res {
                        Ok(ret) => {
                            if ret.is_object() {
                                let r_ret = vm.push_root(ret);
                                let a_then = vm.roots.atoms.intern("then");
                                let then_fn = get_prop_by_atom(vm, vm.root_at(r_ret), a_then);
                                if then_fn.is_object() {
                                    let (r_ok_fn, r_err_fn) = SERVE_CTX.with(|cell| {
                                        let b = cell.borrow();
                                        let ctx = b.as_ref().unwrap();
                                        (ctx.r_handler_resolve, ctx.r_handler_reject)
                                    });
                                    let r_then = vm.push_root(then_fn);
                                    let ok_cb = bind_fn_with_id(vm, r_ok_fn, req_id);
                                    let r_ok = vm.push_root(ok_cb);
                                    let err_cb = bind_fn_with_id(vm, r_err_fn, req_id);
                                    let r_err = vm.push_root(err_cb);
                                    let _ = vm.call_value(
                                        vm.root_at(r_then),
                                        vm.root_at(r_ret),
                                        &[vm.root_at(r_ok), vm.root_at(r_err)],
                                    );
                                    vm.pop_roots(r_ret);
                                    continue;
                                }
                                let ret_live = vm.root_at(r_ret);
                                vm.pop_roots(r_ret);
                                settle_response_value(vm, req_id, ret_live);
                            } else {
                                reply_error_for_req(
                                    vm,
                                    req_id,
                                    500,
                                    "Handler must return a Response",
                                );
                            }
                        }
                        Err(exc) => {
                            let msg = vm.inspect_thrown(exc).format_with_stack();
                            captured_logs
                                .lock()
                                .unwrap()
                                .push((true, format!("tui.serve handler error: {msg}\n")));
                            reply_error_for_req(vm, req_id, 500, "Internal Server Error");
                        }
                    }
                    let _ = vm.drain_microtasks();
                }

                ServeEvent::WsOpen {
                    ws_id,
                    outbound_tx,
                    outbound_bytes,
                    max_outbound_bytes,
                } => {
                    SERVE_CTX.with(|cell| {
                        if let Some(ctx) = cell.borrow_mut().as_mut()
                            && let Some(sock) = ctx.sockets.get_mut(&ws_id)
                        {
                            sock.outbound_tx = Some(outbound_tx);
                            sock.outbound_bytes = Some(outbound_bytes);
                            sock.max_outbound_bytes = max_outbound_bytes;
                        }
                    });
                    set_ws_ready_state(vm, ws_id, 1.0);
                    invoke_ws_callback(vm, ws_id, "onopen", None, captured_logs);
                    let _ = vm.drain_microtasks();
                }

                ServeEvent::WsText {
                    ws_id,
                    text,
                    _guard,
                    _permit,
                } => {
                    let proto = vm.roots.intrinsics.object_proto;
                    if let Ok(ev_obj) = alloc_object_with_proto(vm, proto, 1) {
                        let r_ev = vm.push_root(JsValue::from_object(ev_obj));
                        if let Ok(s_js) = alloc_str(vm, &text) {
                            let _ = set_prop(vm, r_ev, "data", s_js);
                            let ev_v = vm.root_at(r_ev);
                            invoke_ws_callback(vm, ws_id, "onmessage", Some(ev_v), captured_logs);
                        }
                        vm.pop_roots(r_ev);
                    }
                    let _ = vm.drain_microtasks();
                }

                ServeEvent::WsBinary {
                    ws_id,
                    bytes,
                    _guard,
                    _permit,
                } => {
                    deliver_ws_binary(vm, ws_id, bytes, captured_logs);
                }

                ServeEvent::WsBinarySlot { ws_id } => {
                    let bytes_opt = SERVE_CTX.with(|cell| {
                        let b = cell.borrow();
                        let ctx = b.as_ref()?;
                        let sock = ctx.sockets.get(&ws_id)?;
                        sock.latest_slot.as_ref()?.take()
                    });
                    if let Some(bytes) = bytes_opt {
                        deliver_ws_binary(vm, ws_id, bytes, captured_logs);
                    }
                }

                ServeEvent::WsError { ws_id, message } => {
                    let proto = vm.roots.intrinsics.object_proto;
                    if let Ok(ev_obj) = alloc_object_with_proto(vm, proto, 1) {
                        let r_ev = vm.push_root(JsValue::from_object(ev_obj));
                        if let Ok(m_js) = alloc_str(vm, &message) {
                            let _ = set_prop(vm, r_ev, "message", m_js);
                            let ev_v = vm.root_at(r_ev);
                            invoke_ws_callback(vm, ws_id, "onerror", Some(ev_v), captured_logs);
                        }
                        vm.pop_roots(r_ev);
                    }
                    let _ = vm.drain_microtasks();
                }

                ServeEvent::WsClose {
                    ws_id,
                    code,
                    reason,
                } => {
                    set_ws_ready_state(vm, ws_id, 3.0);
                    let proto = vm.roots.intrinsics.object_proto;
                    if let Ok(ev_obj) = alloc_object_with_proto(vm, proto, 2) {
                        let r_ev = vm.push_root(JsValue::from_object(ev_obj));
                        let _ = set_prop(vm, r_ev, "code", JsValue::from_f64(f64::from(code)));
                        if let Ok(r_js) = alloc_str(vm, &reason) {
                            let _ = set_prop(vm, r_ev, "reason", r_js);
                        }
                        let ev_v = vm.root_at(r_ev);
                        invoke_ws_callback(vm, ws_id, "onclose", Some(ev_v), captured_logs);
                        vm.pop_roots(r_ev);
                    }
                    let root = SERVE_CTX.with(|cell| {
                        cell.borrow_mut()
                            .as_mut()
                            .and_then(|ctx| ctx.sockets.remove(&ws_id))
                            .map(|s| s.socket_root)
                    });
                    if let Some(r) = root {
                        vm.unpin_host_root(r);
                    }
                    let _ = vm.drain_microtasks();
                }
            }
        }
        true
    }

    fn deliver_ws_binary(
        vm: &mut Vm,
        ws_id: u64,
        bytes: Vec<u8>,
        captured_logs: &Arc<Mutex<Vec<(bool, String)>>>,
    ) {
        let proto = vm.roots.intrinsics.object_proto;
        if let Ok(ev_obj) = alloc_object_with_proto(vm, proto, 1) {
            let r_ev = vm.push_root(JsValue::from_object(ev_obj));
            if let Ok(ta) = alloc_u8_array(vm, bytes) {
                let _ = set_prop(vm, r_ev, "data", ta);
                let ev_v = vm.root_at(r_ev);
                invoke_ws_callback(vm, ws_id, "onmessage", Some(ev_v), captured_logs);
            }
            vm.pop_roots(r_ev);
        }
        let _ = vm.drain_microtasks();
    }

    pub fn set_serve_reload_state(active_gen: u64, staging: bool) {
        SERVE_CTX.with(|cell| {
            if let Some(ctx) = cell.borrow_mut().as_mut() {
                ctx.active_gen = active_gen;
                ctx.staging = staging;
            }
        });
    }

    pub fn dispose_serve_for_gen(vm: &mut Vm, reload_gen: u64) {
        let ids: Vec<u64> = SERVE_CTX.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|ctx| {
                    ctx.servers
                        .iter()
                        .filter(|(_, s)| s.reload_gen == reload_gen)
                        .map(|(id, _)| *id)
                        .collect()
                })
                .unwrap_or_default()
        });
        for id in ids {
            stop_server(vm, id);
        }
    }

    pub fn clear_serve_tui_api(vm: &mut Vm) {
        let ids: Vec<u64> = SERVE_CTX.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|ctx| ctx.servers.keys().copied().collect())
                .unwrap_or_default()
        });
        for id in ids {
            stop_server(vm, id);
        }
        let leftover_roots: Vec<HostRoot> = SERVE_CTX.with(|cell| {
            let Some(mut ctx) = cell.borrow_mut().take() else {
                return Vec::new();
            };
            if let Some(mut rt) = ctx.runtime.take() {
                rt.shutdown();
            }
            ctx.sockets.into_values().map(|s| s.socket_root).collect()
        });
        for r in leftover_roots {
            vm.unpin_host_root(r);
        }
    }
}

#[cfg(not(feature = "net"))]
mod imp {
    use ibex_standalone::cli_host::event_loop::HostEvent;
    use ibex_value::{HeapPtr32, Value as JsValue};
    use ibex_vm::object::put_own_prop_unchecked;
    use ibex_vm::stack_trace::make_error_with_proto;
    use ibex_vm::{Vm, alloc_external_native_fn, register_named_external_native};
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex};

    fn dispatch_no_net(
        vm: &mut Vm,
        _this: JsValue,
        _args: &[JsValue],
        _op: u16,
    ) -> Result<JsValue, JsValue> {
        let proto = vm.roots.intrinsics.error_proto;
        Err(make_error_with_proto(
            vm,
            proto,
            "Error",
            "tui.serve / tui.upgradeWebSocket require the +net stub profile (rebuild with --profile net)",
        ))
    }

    pub fn install_serve_tui_api(vm: &mut Vm, _wake_tx: Sender<HostEvent>) -> Result<(), String> {
        let mod_id = register_named_external_native(vm, "exact_tui_serve_stub", dispatch_no_net);
        let f_serve = alloc_external_native_fn(vm, "serve", mod_id, 1)
            .map_err(|_| "OOM allocating tui.serve stub".to_string())?;
        let r_s = vm.push_root(JsValue::from_object(f_serve));
        let f_upg = alloc_external_native_fn(vm, "upgradeWebSocket", mod_id, 2)
            .map_err(|_| "OOM allocating tui.upgradeWebSocket stub".to_string())?;
        let r_u = vm.push_root(JsValue::from_object(f_upg));
        let tui_ptr: HeapPtr32 = vm
            .get_global("tui")
            .as_ptr()
            .ok_or_else(|| "globalThis.tui missing".to_string())?;
        let r_tui = vm.push_root(JsValue::from_object(tui_ptr));
        let a_s = vm.roots.atoms.intern("serve");
        let a_u = vm.roots.atoms.intern("upgradeWebSocket");
        let s_v = vm.root_at(r_s);
        let ptr1 = vm.root_at(r_tui).as_ptr().unwrap();
        let _ = put_own_prop_unchecked(vm, ptr1, a_s, s_v);
        let u_v = vm.root_at(r_u);
        let ptr2 = vm.root_at(r_tui).as_ptr().unwrap();
        let _ = put_own_prop_unchecked(vm, ptr2, a_u, u_v);
        vm.pop_roots(r_s);
        Ok(())
    }

    pub fn drain_serve_events(
        _vm: &mut Vm,
        _captured_logs: &Arc<Mutex<Vec<(bool, String)>>>,
    ) -> bool {
        false
    }

    pub fn set_serve_reload_state(_active_gen: u64, _staging: bool) {}
    pub fn dispose_serve_for_gen(_vm: &mut Vm, _reload_gen: u64) {}
    pub fn clear_serve_tui_api(_vm: &mut Vm) {}
}

pub use imp::{
    clear_serve_tui_api, dispose_serve_for_gen, drain_serve_events, install_serve_tui_api,
    set_serve_reload_state,
};
