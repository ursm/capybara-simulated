// V8 APIs rusty_v8 does not bind, for node_handle.rs, script.rs, legacy.rs and module_map.rs (build.rs compiles this
// against the v8 crate's headers).

#include "v8-context.h"
#include "v8-embedder-heap.h"
#include "v8-function.h"
#include "v8-isolate.h"
#include "v8-local-handle.h"
#include "v8-microtask-queue.h"
#include "v8-object.h"
#include "v8-proxy.h"
#include "v8-script.h"
#include "v8-template.h"
#include "v8-traced-handle.h"

// Reset `self` to `other` as a DROPPABLE traced reference: a young, unmodified API object it holds may be dropped by a
// scavenge rather than kept alive by it — and is then reset by the roots handler below.
extern "C" void csim_traced_reset_droppable(v8::TracedReference<v8::Object>* self, v8::Isolate* isolate, const v8::Object* other) {
  auto local = *reinterpret_cast<const v8::Local<v8::Object>*>(&other);
  self->Reset(isolate, local, v8::TracedReference<v8::Object>::IsDroppable{});
}

// Whether `obj` is a node's object: its one internal field the brand its constructor put there (node_handle.rs
// `construct`), the External `brand` — the same object, compared by identity — in one call and V8's inline paths, where
// the bindings' are a call each (a node's tree accessors ask it of their `this` on every read).
extern "C" bool csim_node_branded(const v8::Object* obj, const v8::Data* brand) {
  auto object = *reinterpret_cast<const v8::Local<v8::Object>*>(&obj);
  auto expected = *reinterpret_cast<const v8::Local<v8::Data>*>(&brand);
  return object->InternalFieldCount() == 1 && object->GetInternalField(0) == expected;
}

// The id of the compiled script `script` (UnboundScript::GetId), which its code's stack frames name it by
// (StackFrame::GetScriptId) — rusty_v8 binds none.
extern "C" int csim_script_id(const v8::Script* script) {
  auto local = *reinterpret_cast<const v8::Local<v8::Script>*>(&script);
  return local->GetUnboundScript()->GetId();
}

// Clear `self` — which needs no isolate, as a roots handler has none to give.
extern "C" void csim_traced_clear(v8::TracedReference<v8::Object>* self) {
  self->Reset();
}

// The function `f` calls: a bound function's target, a callable proxy's, through every bind and proxy
// (Function::GetBoundFunction, Proxy::GetTarget), or `f` itself — a handle of the current scope. (Its `Local` an indirect
// one, a slot's address, as V8 is built without V8_ENABLE_DIRECT_HANDLE — as `csim_traced_reset_droppable`'s.)
extern "C" const v8::Function* csim_bound_target(const v8::Function* f) {
  v8::Local<v8::Value> fn = *reinterpret_cast<const v8::Local<v8::Function>*>(&f);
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
  auto tpl = *reinterpret_cast<v8::Local<v8::ObjectTemplate>*>(&t);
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
  auto ctx = *reinterpret_cast<const v8::Local<v8::Context>*>(&context);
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
// `csim_key_generated_code` makes every realm's — and allows it all, WebAssembly's too.)
#include "v8-callbacks.h"
#include "v8-debug.h"
#include "v8-primitive.h"

#include <cstdio>
#include <string_view>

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
  if (!source->IsString()) return {true, {}};
  v8::Isolate* isolate = v8::Isolate::GetCurrent();
  v8::Local<v8::String> text = source.As<v8::String>();
  if (!names_import(isolate, text)) return {true, {}};
  char maker[48];
  int length = std::snprintf(maker, sizeof maker, "\n//# csim-maker=%d", v8::StackTrace::CurrentScriptId(isolate));
  v8::Local<v8::String> tail;
  if (!v8::String::NewFromOneByte(isolate, reinterpret_cast<const uint8_t*>(maker), v8::NewStringType::kNormal, length).ToLocal(&tail)) return {true, {}};
  return {true, v8::String::Concat(isolate, text, tail)};
}

bool wasm_code(v8::Local<v8::Context>, v8::Local<v8::String>) { return true; }
}  // namespace

// Key the code `context`'s scripts generate from strings by the script that makes it (`generated_code`): the isolate's
// hook — set again per realm, the same one — and the context's flag that has V8 call it.
extern "C" void csim_key_generated_code(v8::Isolate* isolate, const v8::Context* context) {
  auto ctx = *reinterpret_cast<const v8::Local<v8::Context>*>(&context);
  isolate->SetModifyCodeGenerationFromStringsCallback(generated_code);
  isolate->SetAllowWasmCodeGenerationCallback(wasm_code);
  ctx->AllowCodeGenerationFromStrings(false);
}

// The realm `context` is made for, as its embedder data field `index` holds it (dom.rs `install`) — V8's own field, which
// rusty_v8's context slots are not: theirs give each context an annex, and with it a finalizer to run at teardown. Its
// annex pointer is the field before, `annex`: where the context had no field that far, growing it to `index` leaves
// that one undefined, which reads back as a pointer, so it is held null — none read where none was made.
extern "C" void csim_context_set_realm(v8::Isolate* isolate, const v8::Context* context, int annex, int index, int realm) {
  auto ctx = *reinterpret_cast<const v8::Local<v8::Context>*>(&context);
  bool had_annex = static_cast<int>(ctx->GetNumberOfEmbedderDataFields()) > annex;
  ctx->SetEmbedderDataV2(index, v8::Integer::New(isolate, realm));
  if (!had_annex) ctx->SetAlignedPointerInEmbedderData(annex, nullptr, v8::kEmbedderDataTypeTagDefault);
}

// …and the realm of the context running: an op's own, `fallback` where that context holds none. Calling an API function
// enters the context it was made in (execution.cc `Invoke`'s `SaveAndSwitchContext`; CallFunction loads the callee's
// context), and optimised code hands the API call builtin its caller's context only because V8 never inlines an API
// call across native contexts (js-call-reducer.cc "Don't inline cross native context", Maglev's
// `TryBuildCallKnownJSFunction`, builtins-x64.cc `Generate_CallApiCallbackImpl`): a V8 that did would misroute ops.
extern "C" int csim_current_realm(v8::Isolate* isolate, int index, int fallback) {
  v8::Local<v8::Context> ctx = isolate->GetCurrentContext();
  if (ctx.IsEmpty() || static_cast<int>(ctx->GetNumberOfEmbedderDataFields()) <= index) return fallback;
  v8::Local<v8::Data> realm = ctx->GetEmbedderDataV2(index);
  return realm->IsValue() && realm.As<v8::Value>()->IsInt32() ? realm.As<v8::Int32>()->Value() : fallback;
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
