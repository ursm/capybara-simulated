// A worker as a realm's `new Worker()` or `new SharedWorker()` makes it (HTML §10.2.6.3, "run a worker"): what the host
// spawns it by (Browser#worker_spawn), and what it takes of its creator, its owner — the calling realm, a window's or the
// worker's a nested one is made in.

use crate::dom::{realm, realm_id, register};
use crate::subresource_obtain::{text, text_or_null};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "workerCreation", worker_creation_op);
}

// __dom.workerCreation(url, shared, type, name, credentials) -> the worker of the script at `url` as the host spawns it:
// `{url, shared, type, name, credentials}`, and of its creator:
// - `realm` what it dies with: the creator's number — a frame's, discarded with its document — or the negative of the parent
//   worker's handle, whose isolate its messages go back through (sw_objects.rs `client_tag`);
// - `clientUrl`, `policy` what its script's request refers by, the creator its client (referrer.rs `client_referrer`) — and
//   `clientOrigin` that request's origin, an opaque one's `null`;
// - `csp` its CSP list, which a worker of a local URL has for its own, and `cspCheck` what that list checks the worker's
//   script by (csp.rs `RequestCheck`, null for none);
// - `creatorKey` its origin's key, which a blob: worker, whose script's URL has no origin of its own, takes for its own
//   (worker_records.rs `worker_origin_key`), and `cluster` its agent cluster's, a dedicated worker's too;
// - `site` its storage key's top-level site, `siteForCookies` its document's site for cookies (none a worker's: the host's
//   record of it has it) — both the worker's;
// - `controller` the service worker that controls it, 0 for none, which a dedicated worker of an opaque script URL inherits;
// - `isolated`, `secure` whether it is cross-origin isolated and a secure context, as the worker is;
// - `origin` the time it is made at and what its clock begins with (agent_clock.rs `worker_origin`).
fn worker_creation_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let shared = args.get(1).is_true();
    let cid = realm_id(scope);
    let origin = crate::agent_clock::worker_origin(scope, cid, true);
    let cluster = crate::realm_location::agent_cluster_key(scope, cid);
    let arena = realm(scope, cid);
    let client = crate::sw_objects::client_tag(arena, cid);
    let creator_key = arena.location.origin_key(cid);
    let site = crate::blob_rules::partition_site(arena, cid);
    let site_for_cookies = if client < 0 { None } else { crate::referrer::site_for_cookies(arena, cid) };
    let controller = if shared { 0 } else { crate::sw_registry::controller_of(arena, cid, false) };
    let (isolated, secure) = (arena.location.cross_origin_isolated(), arena.secure_context(cid));
    let (client_url, policy) = crate::referrer::client_referrer(arena, cid);
    let (csp, csp_check) = (arena.csp_container_list(), arena.csp_request_check());
    let fields = [
        ("url", v8::Local::new(scope, args.get(0))),
        ("shared", v8::Boolean::new(scope, shared).into()),
        ("type", v8::Local::new(scope, args.get(2))),
        ("name", v8::Local::new(scope, args.get(3))),
        ("credentials", v8::Local::new(scope, args.get(4))),
        ("realm", v8::Integer::new(scope, client).into()),
        ("clientUrl", text(scope, &client_url)),
        ("clientOrigin", text(scope, crate::realm_location::key_origin(&creator_key))),
        ("policy", text(scope, policy)),
        ("csp", text_or_null(scope, csp.as_deref())),
        ("cspCheck", crate::referrer::csp_check_value(scope, csp_check)),
        ("creatorKey", text(scope, &creator_key)),
        ("cluster", text(scope, &cluster)),
        ("site", text(scope, &site)),
        ("siteForCookies", text_or_null(scope, site_for_cookies.as_deref())),
        ("controller", v8::Integer::new_from_unsigned(scope, controller).into()),
        ("isolated", v8::Boolean::new(scope, isolated).into()),
        ("secure", v8::Boolean::new(scope, secure).into()),
        ("origin", origin.into()),
    ];
    rv.set(crate::dom::record(scope, &fields).into());
}
