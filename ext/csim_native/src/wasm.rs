// The WebAssembly JS API's embedder hooks. `WebAssembly.compile` / `instantiate` settle their promise as a task of
// the realm's event loop (the WebAssembly JS API's "asynchronously compile a WebAssembly module": resolve "in a
// queued task") — V8 hands the embedder the resolution (`SetWasmAsyncResolvePromiseCallback`) and this queues it, a
// timer task of the bindings (their `setTimeout` step), never inside the call that started it. (V8 compiles on the calling
// thread, `--no-wasm-async-compilation` (v8_runtime.rb): its asynchronous compile finishes on platform tasks the
// driver's event loop does not run.)
//
// …and the WebAssembly Web API's: `compileStreaming` / `instantiateStreaming` are V8's, which awaits their source and
// hands the embedder what it is (`SetWasmStreamingCallback`) — a response or not judged here, its body read by the
// bindings (fetch.js `wasmResponse`), its bytes V8's to compile and the promise to settle.

use crate::dom::{call_host_step, dom, register};

// A resolution V8 handed over and its task has not run: the realm it is of (its entries go with it — a frame removed
// or navigated, whose timers never run: `drop_realm`), the promise's resolver, the value, and whether it succeeded.
pub(crate) type Pending = (i32, v8::Global<v8::PromiseResolver>, v8::Global<v8::Value>, bool);

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    scope.set_wasm_async_resolve_promise_callback(resolve_later);
    scope.set_wasm_streaming_callback(stream);
    register(scope, ns, "wasmResponse", wasm_response_op, context_id);
    register(scope, ns, "wasmStreamed", wasm_streamed_op, context_id);
}

// A stream V8 awaits the bytes of, and the realm it is of.
pub(crate) type Stream = (i32, v8::WasmStreaming<false>);

fn stream(scope: &mut v8::PinScope<'_, '_>, source: v8::Local<'_, v8::Value>, streaming: v8::WasmStreaming<false>) {
    let global = scope.get_current_context().global(scope);
    let realm = crate::dom::realm_of_global(scope, global).unwrap_or(0);
    let d = dom(scope);
    d.next_wasm_stream = d.next_wasm_stream.wrapping_add(1);
    let id = d.next_wasm_stream;
    d.wasm_streams.insert(id, (realm, streaming));
    let id = v8::Integer::new_from_unsigned(scope, id).into();
    call_host_step(scope, "wasmResponse", &[source, id]);
}

// "Compile a potential WebAssembly response" (§2) steps 1-7: why a response of `content_type`, CORS-same-origin or not
// and of an ok status or not, is none to compile. (Its type is the whole value: no parameters, "including the empty
// `application/wasm;`".)
fn refusal(content_type: Option<&str>, cors_same_origin: bool, ok: bool) -> Option<&'static str> {
    let of_wasm = content_type.is_some_and(|t| t.trim_matches(['\t', ' ']).eq_ignore_ascii_case("application/wasm"));
    if !of_wasm {
        Some("Incorrect response MIME type. Expected 'application/wasm'.")
    } else if !cors_same_origin {
        Some("Response is not CORS-same-origin.")
    } else if !ok {
        Some("HTTP status code is not ok")
    } else {
        None
    }
}

// __dom.wasmResponse(stream, state, contentType) -> whether the stream's source is a response to compile, whose body
// `wasmStreamed` is to be given; its promise rejected where it is not (`state` undefined: it is no Response).
fn wasm_response_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return };
    let content_type = args.get(2).is_string().then(|| args.get(2).to_rust_string_lossy(scope));
    let judged = crate::response_state::with_response(scope, args.get(1), |r| {
        (refusal(content_type.as_deref(), r.cors_same_origin(), r.ok()), r.url().to_owned())
    });
    let (refused, url) = judged.unwrap_or((Some("An argument must be provided, which must be a Response or Promise<Response> object"), String::new()));
    let Some(reason) = refused else {
        if let Some((_, streaming)) = dom(scope).wasm_streams.get_mut(&id) {
            streaming.set_url(&url);
        }
        return rv.set_bool(true);
    };
    let Some(message) = v8::String::new(scope, reason) else { return };
    let error = v8::Exception::type_error(scope, message);
    if let Some((_, streaming)) = dom(scope).wasm_streams.remove(&id) {
        streaming.abort(Some(error));
    }
}

// __dom.wasmStreamed(stream, bytes, reason): the response's body, read whole — or, `bytes` null, why it could not be.
fn wasm_streamed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return };
    let Some((_, mut streaming)) = dom(scope).wasm_streams.remove(&id) else { return };
    if args.get(1).is_null() {
        streaming.abort(Some(args.get(2)));
    } else if let Some(bytes) = crate::blob_data::bytes_arg(scope, args.get(1)) {
        streaming.on_bytes_received(&bytes);
        streaming.finish();
    }
}

unsafe extern "C" fn resolve_later(
    _isolate: v8::UnsafeRawIsolatePtr,
    context: v8::Local<v8::Context>,
    resolver: v8::Local<v8::PromiseResolver>,
    result: v8::Local<v8::Value>,
    success: v8::WasmAsyncSuccess,
) {
    v8::callback_scope!(unsafe scope, context);
    let global = context.global(scope);
    let realm = crate::dom::realm_of_global(scope, global).unwrap_or(0);
    let pending = (realm, v8::Global::new(scope, resolver), v8::Global::new(scope, result), success == v8::WasmAsyncSuccess::Success);
    let d = dom(scope);
    d.next_wasm_resolution = d.next_wasm_resolution.wrapping_add(1);
    let id = d.next_wasm_resolution;
    d.wasm_resolutions.insert(id, pending);
    let data = v8::Integer::new_from_unsigned(scope, id).into();
    let queued = v8::Function::builder(settle).data(data).build(scope).and_then(|task| {
        let queue = crate::dom::host_step(scope, "setTimeout")?;
        let recv = v8::undefined(scope).into();
        queue.call(scope, recv, &[task.into()])
    });
    // (…a realm with no event loop of the bindings' — none to queue on — settles it now)
    if queued.is_none() {
        settle_now(scope, id);
    }
}

// The task: the resolution settled.
fn settle(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(id) = args.data().uint32_value(scope) {
        settle_now(scope, id);
    }
}
fn settle_now(scope: &mut v8::PinScope<'_, '_>, id: u32) {
    let Some((_, resolver, value, ok)) = dom(scope).wasm_resolutions.remove(&id) else { return };
    let (resolver, value) = (v8::Local::new(scope, resolver), v8::Local::new(scope, value));
    if ok {
        resolver.resolve(scope, value);
    } else {
        resolver.reject(scope, value);
    }
}

// A realm's resolutions and streams let go of with it (`Dom::forget_realm_objects`): its event loop never runs their
// tasks.
pub(crate) fn drop_realm(d: &mut crate::dom::Dom, cid: i32) {
    d.wasm_resolutions.retain(|_, p| p.0 != cid);
    d.wasm_streams.retain(|_, s| s.0 != cid);
}

#[cfg(test)]
mod tests {
    use super::refusal;

    #[test]
    fn a_response_to_compile_is_one_of_the_wasm_type_alone() {
        for (content_type, compiled) in [
            ("application/wasm", true),
            (" \tApplication/WASM \t", true),
            ("application/wasm;", false),
            ("application/wasm; charset=x", false),
            ("application/wasm, application/wasm", false),
            ("", false),
        ] {
            assert_eq!(refusal(Some(content_type), true, true).is_none(), compiled, "{content_type:?}");
        }
        assert!(refusal(None, true, true).is_some());
        assert!(refusal(Some("application/wasm"), false, true).is_some());
        assert!(refusal(Some("application/wasm"), true, false).is_some());
    }
}
