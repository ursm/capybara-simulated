// V8 APIs rusty_v8 does not bind, for node_handle.rs, script.rs, legacy.rs and module_map.rs (build.rs compiles this
// against the v8 crate's headers).

#include <bit>
#include <vector>

#include "v8-container.h"
#include "v8-context.h"
#include "v8-embedder-heap.h"
#include "v8-exception.h"
#include "v8-function.h"
#include "v8-isolate.h"
#include "v8-local-handle.h"
#include "v8-microtask-queue.h"
#include "v8-object.h"
#include "v8-primitive.h"
#include "v8-proxy.h"
#include "v8-script.h"
#include "v8-template.h"
#include "v8-traced-handle.h"

// rusty_v8 hands a `Local<T>` across as a `const T*`: the handle's slot address, as V8 is built without
// V8_ENABLE_DIRECT_HANDLE. This takes it back, bit for bit (a cast through the pointer's own address would read a
// `T*` as a `Local<T>`, which the aliasing rules don't allow).
template <class T>
v8::Local<T> local_of(const T* handle) {
  return std::bit_cast<v8::Local<T>>(handle);
}

// Reset `self` to `other` as a DROPPABLE traced reference: a young, unmodified API object it holds may be dropped by a
// scavenge rather than kept alive by it — and is then reset by the roots handler below.
extern "C" void csim_traced_reset_droppable(v8::TracedReference<v8::Object>* self, v8::Isolate* isolate, const v8::Object* other) {
  auto local = local_of(other);
  self->Reset(isolate, local, v8::TracedReference<v8::Object>::IsDroppable{});
}

// Whether `obj` is a node's object: its one internal field the brand its constructor put there (node_handle.rs
// `construct`), the External `brand` — the same object, compared by identity — in one call and V8's inline paths, where
// the bindings' are a call each (a node's tree accessors ask it of their `this` on every read).
extern "C" bool csim_node_branded(const v8::Object* obj, const v8::Data* brand) {
  auto object = local_of(obj);
  auto expected = local_of(brand);
  return object->InternalFieldCount() == 1 && object->GetInternalField(0) == expected;
}

// The id of the compiled script `script` (UnboundScript::GetId), which its code's stack frames name it by
// (StackFrame::GetScriptId) — rusty_v8 binds none.
extern "C" int csim_script_id(const v8::Script* script) {
  auto local = local_of(script);
  return local->GetUnboundScript()->GetId();
}

// Clear `self` — which needs no isolate, as a roots handler has none to give.
extern "C" void csim_traced_clear(v8::TracedReference<v8::Object>* self) {
  self->Reset();
}

// The function `f` calls: a bound function's target, a callable proxy's, through every bind and proxy
// (Function::GetBoundFunction, Proxy::GetTarget), or `f` itself — a handle of the current scope, handed back as
// `local_of` takes one.
extern "C" const v8::Function* csim_bound_target(const v8::Function* f) {
  v8::Local<v8::Value> fn = local_of(f);
  for (;;) {
    v8::Local<v8::Value> target = fn->IsProxy() ? fn.As<v8::Proxy>()->GetTarget() : fn.As<v8::Function>()->GetBoundFunction();
    if (!target->IsFunction()) break;
    fn = target;
  }
  return *fn.As<v8::Function>();
}

// A new ArrayBuffer of `n` zero bytes, made as a script's typed array makes one (BackingStore::Allocate: the heap told of
// them as they are allocated, and collecting for room where it has none, which a store made elsewhere and attached later
// never does) — a handle of the current scope, or null where V8 answers that it cannot have them, as ArrayBuffer::New would
// not. (Out of address space, measured, V8's heap runs out first: a V8OutOfMemoryError in Ruby, not a page's RangeError.)
extern "C" const v8::ArrayBuffer* csim_array_buffer_maybe_new(v8::Isolate* isolate, size_t n) {
  v8::Local<v8::ArrayBuffer> buffer;
  return v8::ArrayBuffer::MaybeNew(isolate, n).ToLocal(&buffer) ? *buffer : nullptr;
}

// …an object of the template `t` HTML's [[IsHTMLDDA]] one (V8's undetectable: typeof "undefined", falsy, == null) and
// callable, a call of it the function its internal field `ALL_CALL_FIELD` holds, of its first argument — the one
// HTMLAllCollection's [[Call]] reads — and of no receiver (legacy.rs `allCollectionObject`: the object called is the
// callback's `This`).
namespace {
constexpr int ALL_CALL_FIELD = 4;
void call_field(const v8::FunctionCallbackInfo<v8::Value>& info) {
  v8::Isolate* isolate = info.GetIsolate();
  v8::Local<v8::Data> field = info.This()->GetInternalField(ALL_CALL_FIELD);
  if (!field->IsValue() || !field.As<v8::Value>()->IsFunction()) return;
  v8::Local<v8::Value> argv[1] = {info[0]};
  v8::Local<v8::Value> result;
  if (field.As<v8::Function>()->Call(isolate->GetCurrentContext(), v8::Undefined(isolate), info.Length() > 0 ? 1 : 0, argv).ToLocal(&result)) {
    info.GetReturnValue().Set(result);
  }
}
}  // namespace
extern "C" void csim_template_undetectable_callable(v8::ObjectTemplate* t) {
  auto tpl = local_of(t);
  tpl->MarkAsUndetectable();
  tpl->SetCallAsFunctionHandler(call_field);
}

// What a dropped object's wrappable is told (node_handle.rs `csim_node_reset_root`).
extern "C" void csim_node_reset_root(void* wrappable);

namespace {

// What V8 asks when a scavenge drops a young, unmodified wrapper a droppable reference held: the embedder clears that
// reference, found through the object it wraps under `tag` (Blink's model). It MUST be cleared: one left set is zapped
// by V8 and crashes the next scavenge — so only a wrapper filed under `tag` may ever be held by a droppable reference.
class RootsHandler final : public v8::EmbedderRootsHandler {
 public:
  RootsHandler(v8::Isolate* isolate, uint16_t tag) : isolate_(isolate), tag_(tag) {}
  void ResetRoot(const v8::TracedReference<v8::Value>& handle) override {
    auto tag = static_cast<v8::CppHeapPointerTag>(tag_);
    void* wrappable = v8::Object::Unwrap(isolate_, handle.As<v8::Object>(), v8::CppHeapPointerTagRange(tag, tag));
    if (wrappable) csim_node_reset_root(wrappable);
  }

 private:
  v8::Isolate* isolate_;
  uint16_t tag_;
};

}  // namespace

// Install the handler for the wrappers filed under `tag` on `isolate` — once, as the isolate's node template is made.
// (It lives as long as the process: one small object an isolate.)
extern "C" void csim_install_roots_handler(v8::Isolate* isolate, uint16_t tag) {
  isolate->SetEmbedderRootsHandler(new RootsHandler(isolate, tag));
}

// The incumbent realm's context — HTML's, V8's: that of the topmost JavaScript function on the stack (a native function's
// caller's, through any bound function between), else the entered one (navigables.rs `incumbentOperation`). A handle of the
// current scope, an indirect one as `csim_bound_target`'s.
extern "C" const v8::Context* csim_incumbent_context(v8::Isolate* isolate) {
  return *isolate->GetIncumbentContext();
}

// What an agent's clock is told as a microtask checkpoint of its isolate completes (agent_clock.rs).
extern "C" void csim_agent_checkpoint_done(v8::Isolate* isolate);

namespace {
void checkpoint_done(v8::Isolate* isolate, void*) { csim_agent_checkpoint_done(isolate); }
}  // namespace

// Watch the checkpoints of `context`'s microtask queue — its own, or the isolate's default one — completing: once a queue
// (V8 keeps no duplicate of a callback and its data).
extern "C" void csim_watch_checkpoints(v8::Isolate* isolate, const v8::Context* context) {
  auto ctx = local_of(context);
  v8::MicrotaskQueue* queue = ctx->GetMicrotaskQueue();
  if (queue != nullptr) {
    queue->RemoveMicrotasksCompletedCallback(checkpoint_done, nullptr);
    queue->AddMicrotasksCompletedCallback(checkpoint_done, nullptr);
  } else {
    isolate->RemoveMicrotasksCompletedCallback(checkpoint_done, nullptr);
    isolate->AddMicrotasksCompletedCallback(checkpoint_done, nullptr);
  }
}

// Code a script generates from a string — `eval`, `Function` — is the script's that made it (ECMA-262: its
// ScriptOrModule, whose base URL and fetch options an `import()` in it takes), and V8 gives it that script's host-defined
// options as it compiles it; but the cache it keeps `Function`'s and an indirect `eval`'s code in keys on the source
// alone, so a second script making code of the same text is handed the first one's, referrer and all (WPT
// dynamic-import/code-cache-base-url). So the source is keyed by its maker before V8 looks it up: a trailing comment
// naming the id of the script that calls for it — not part of the function `toString` shows, nor of any position in it
// — and only where the text names `import` at all, a keyword no escape can spell: the rest shares its code as before.
// (…as does code that spells `import` only as it runs — `eval("eval('imp' + 'ort(…)')")` of one text in two scripts: the
// outer code is shared, and the inner one made by it is the first maker's. Keying every source closes that, and costs
// each `eval` and `Function` call a string and a script id: an eval loop of short sources ran 3.3 times as long, a direct
// eval's 5 times, +27% and +24% instructions — csim-bench pp15 `ab_all.txt`, 2026-12-08.)
// (…Blink's hook for the same: V8 calls it for a context that does not allow code generation from strings, which
// `csim_key_generated_code` makes every realm's — and asks the realm's Content Security Policy whether it allows it,
// WebAssembly's too: csp.rs `csim_codegen_blocked`, which answers at once for an isolate no policy was ever seen in.)
#include "v8-callbacks.h"
#include "v8-debug.h"
#include "v8-primitive.h"

#include <cstdio>
#include <string_view>

extern "C" bool csim_codegen_blocked(v8::Isolate* isolate, const v8::Context* context, const v8::Value* source, bool wasm);

namespace {
// Whether `source` names `import`: its characters read where they are (a flat string's in place; one built of pieces
// flattened once, as compiling it would).
bool names_import(v8::Isolate* isolate, v8::Local<v8::String> source) {
  if (source->Length() < 6) return false;
  v8::String::ValueView view(isolate, source);
  if (view.is_one_byte()) {
    return std::string_view(reinterpret_cast<const char*>(view.data8()), view.length()).find("import") != std::string_view::npos;
  }
  return std::u16string_view(reinterpret_cast<const char16_t*>(view.data16()), view.length()).find(u"import") != std::u16string_view::npos;
}

v8::ModifyCodeGenerationFromStringsResult generated_code(v8::Local<v8::Context> context, v8::Local<v8::Value> source, bool) {
  v8::Isolate* isolate = v8::Isolate::GetCurrent();
  if (source->IsString() && csim_codegen_blocked(isolate, *context, *source, false)) return {false, {}};
  if (!source->IsString()) return {true, {}};
  v8::Local<v8::String> text = source.As<v8::String>();
  if (!names_import(isolate, text)) return {true, {}};
  char maker[48];
  int length = std::snprintf(maker, sizeof maker, "\n//# csim-maker=%d", v8::StackTrace::CurrentScriptId(isolate));
  v8::Local<v8::String> tail;
  if (!v8::String::NewFromOneByte(isolate, reinterpret_cast<const uint8_t*>(maker), v8::NewStringType::kNormal, length).ToLocal(&tail)) return {true, {}};
  return {true, v8::String::Concat(isolate, text, tail)};
}

bool wasm_code(v8::Local<v8::Context> context, v8::Local<v8::String> source) {
  return !csim_codegen_blocked(v8::Isolate::GetCurrent(), *context, *source, true);
}
}  // namespace

// Key the code `context`'s scripts generate from strings by the script that makes it (`generated_code`): the isolate's
// hook — set again per realm, the same one — and the context's flag that has V8 call it.
extern "C" void csim_key_generated_code(v8::Isolate* isolate, const v8::Context* context) {
  auto ctx = local_of(context);
  isolate->SetModifyCodeGenerationFromStringsCallback(generated_code);
  isolate->SetAllowWasmCodeGenerationCallback(wasm_code);
  ctx->AllowCodeGenerationFromStrings(false);
}

// What `context`'s embedder data field `index` holds, an integer: the realm it is made for, whether it is retired
// (dom.rs `install`, `retire_context`) — V8's own fields, which rusty_v8's context slots are not: theirs give each context
// an annex, and with it a finalizer to run at teardown. Its annex pointer is the field `annex`, before them: where the
// context had no field that far, growing it to `index` leaves that one undefined, which reads back as a pointer, so it
// is held null — none read where none was made.
extern "C" void csim_context_set_field(v8::Isolate* isolate, const v8::Context* context, int annex, int index, int value) {
  auto ctx = local_of(context);
  bool had_annex = static_cast<int>(ctx->GetNumberOfEmbedderDataFields()) > annex;
  ctx->SetEmbedderDataV2(index, v8::Integer::New(isolate, value));
  if (!had_annex) ctx->SetAlignedPointerInEmbedderData(annex, nullptr, v8::kEmbedderDataTypeTagDefault);
}

namespace {
// …read back: `fallback` where the context has none.
int context_field(v8::Local<v8::Context> ctx, int index, int fallback) {
  if (static_cast<int>(ctx->GetNumberOfEmbedderDataFields()) <= index) return fallback;
  v8::Local<v8::Data> value = ctx->GetEmbedderDataV2(index);
  return value->IsValue() && value.As<v8::Value>()->IsInt32() ? value.As<v8::Int32>()->Value() : fallback;
}
}  // namespace

// …and the realm of the context running: an op's own, `fallback` where that context holds none. Calling an API function
// enters the context it was made in (execution.cc `Invoke`'s `SaveAndSwitchContext`; CallFunction loads the callee's
// context), and optimised code hands the API call builtin its caller's context only because V8 never inlines an API
// call across native contexts (js-call-reducer.cc "Don't inline cross native context", Maglev's
// `TryBuildCallKnownJSFunction`, builtins-x64.cc `Generate_CallApiCallbackImpl`): a V8 that did would misroute ops.
extern "C" int csim_current_realm(v8::Isolate* isolate, int index, int fallback) {
  v8::Local<v8::Context> ctx = isolate->GetCurrentContext();
  return ctx.IsEmpty() ? fallback : context_field(ctx, index, fallback);
}

// …and whether the realm of `obj` has field `index` set: a function's the realm of the function it calls, through every
// bind and proxy (ECMAScript GetFunctionRealm), any other object's the one it was made in, a proxy's its target's — none
// where V8 knows of no creation context (a revoked proxy's).
extern "C" bool csim_realm_field_set(v8::Isolate* isolate, const v8::Object* obj, int index) {
  v8::Local<v8::Value> value = local_of(obj);
  for (;;) {
    v8::Local<v8::Value> next;
    if (value->IsProxy()) next = value.As<v8::Proxy>()->GetTarget();
    else if (value->IsFunction()) next = value.As<v8::Function>()->GetBoundFunction();
    if (next.IsEmpty() || !next->IsObject()) break;
    value = next;
  }
  v8::Local<v8::Context> ctx;
  if (!value->IsObject() || !value.As<v8::Object>()->GetCreationContext(isolate).ToLocal(&ctx)) return false;
  return context_field(ctx, index, 0) != 0;
}

#include "cppgc/testing.h"
#include "v8-cppgc.h"

// A full collection of `isolate`'s heaps — LowMemoryNotification's, a forced one — with the native stack declared to hold
// no pointer into the C++ heap, which it then does not scan (node_handle.rs `collectGarbage`).
extern "C" void csim_collect_garbage_precisely(v8::Isolate* isolate) {
  cppgc::testing::OverrideEmbedderStackStateScope precise(isolate->GetCppHeap()->GetHeapHandle(), cppgc::EmbedderStackState::kNoHeapPointers);
  isolate->LowMemoryNotification();
}

#include "v8-profiler.h"

// `isolate`'s heap profiler, which V8's internal one is (api.cc `Isolate::GetHeapProfiler`) and its heap is reached
// through (node_handle.rs `collect_discarded`).
extern "C" const void* csim_heap_profiler(v8::Isolate* isolate) {
  return isolate->GetHeapProfiler();
}

// The `stack` of an error as the page sees it: the bindings' own frames — the snapshot's script's, which a browser has in
// C++ — left out of the call sites V8 captured, and the rest made of them as V8 does (messages.cc
// `ErrorUtils::FormatStackTrace`): what the realm's own `Error.prepareStackTrace` answers, where a page set one, else
// the error's text and a line for each. (Those left out have had their places in `Error.stackTraceLimit`: V8 keeps no more of
// the page's.) Called as a `stack` is first read; an exception goes on to whoever read it.
namespace {
bool driver_site(v8::Isolate* isolate, v8::Local<v8::Context> context, v8::Local<v8::Object> site) {
  auto asked = [&](const char* method) -> v8::Local<v8::Value> {
    v8::TryCatch caught(isolate);
    v8::Local<v8::Value> f, answer;
    if (!site->Get(context, v8::String::NewFromUtf8(isolate, method).ToLocalChecked()).ToLocal(&f) || !f->IsFunction()) return v8::Undefined(isolate);
    if (!f.As<v8::Function>()->Call(context, site, 0, nullptr).ToLocal(&answer)) return v8::Undefined(isolate);
    return answer;
  };
  // (…code the page evaluated its own, whatever `//# sourceURL` it has)
  return asked("getScriptNameOrSourceURL")->StrictEquals(v8::String::NewFromUtf8Literal(isolate, "<snapshot>")) && !asked("isEval")->IsTrue();
}

v8::MaybeLocal<v8::Value> page_stack(v8::Local<v8::Context> context, v8::Local<v8::Value> error, v8::Local<v8::Array> sites) {
  v8::Isolate* isolate = v8::Isolate::GetCurrent();
  v8::EscapableHandleScope handles(isolate);
  v8::Context::Scope entered(context);
  v8::LocalVector<v8::Value> shown(isolate);
  for (uint32_t i = 0; i < sites->Length(); i++) {
    v8::Local<v8::Value> site;
    if (!sites->Get(context, i).ToLocal(&site)) return {};
    if (!site->IsObject() || !driver_site(isolate, context, site.As<v8::Object>())) shown.push_back(site);
  }
  // (…the realm's Error by its prototype, whatever a page made of its global of the name)
  v8::Local<v8::Value> constructor, prepare;
  auto made = v8::Exception::Error(v8::String::Empty(isolate)).As<v8::Object>();
  if (!made->Get(context, v8::String::NewFromUtf8Literal(isolate, "constructor")).ToLocal(&constructor)) return {};
  if (constructor->IsObject()) {
    if (!constructor.As<v8::Object>()->Get(context, v8::String::NewFromUtf8Literal(isolate, "prepareStackTrace")).ToLocal(&prepare)) return {};
    if (prepare->IsFunction()) {
      v8::Local<v8::Value> args[] = {error, v8::Array::New(isolate, shown.data(), shown.size())}, stack;
      if (!prepare.As<v8::Function>()->Call(context, constructor, 2, args).ToLocal(&stack)) return {};
      return handles.Escape(stack);
    }
  }
  // (…V8's own text, which a read within this one is answered with: its frames, the last of it, made again but for the
  // driver's)
  v8::Local<v8::Value> whole;
  if (!error->IsObject() || !error.As<v8::Object>()->Get(context, v8::String::NewFromUtf8Literal(isolate, "stack")).ToLocal(&whole)) return {};
  if (!whole->IsString() || shown.size() == sites->Length()) return handles.Escape(whole);
  int frames = 0;
  auto kept = v8::String::Empty(isolate);
  for (uint32_t i = 0, next = 0; i < sites->Length(); i++) {
    v8::Local<v8::Value> site;
    v8::Local<v8::String> line;
    if (!sites->Get(context, i).ToLocal(&site) || !site->ToString(context).ToLocal(&line)) return {};
    line = v8::String::Concat(isolate, v8::String::NewFromUtf8Literal(isolate, "\n    at "), line);
    frames += line->Length();
    if (next < shown.size() && shown[next] == site) {
      kept = v8::String::Concat(isolate, kept, line);
      next++;
    }
  }
  auto text = whole.As<v8::String>();
  if (text->Length() < frames) return handles.Escape(whole);
  std::vector<uint16_t> head(text->Length() - frames);
  text->WriteV2(isolate, 0, head.size(), head.data());
  v8::Local<v8::String> header;
  if (!v8::String::NewFromTwoByte(isolate, head.data(), v8::NewStringType::kNormal, static_cast<int>(head.size())).ToLocal(&header)) return handles.Escape(whole);
  return handles.Escape(v8::String::Concat(isolate, header, kept));
}
}  // namespace

extern "C" void csim_hide_driver_frames(v8::Isolate* isolate) {
  isolate->SetPrepareStackTraceCallback(page_stack);
}
