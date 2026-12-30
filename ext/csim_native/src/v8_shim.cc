// V8 APIs rusty_v8 does not bind, for node_handle.rs, script.rs, legacy.rs and module_map.rs (build.rs compiles this
// against the v8 crate's headers).

#include <algorithm>
#include <bit>
#include <climits>
#include <string>
#include <string_view>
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
#include "v8-external.h"
#include "v8-primitive.h"

#include <cstdio>

extern "C" bool csim_codegen_blocked(v8::Isolate* isolate, const v8::Context* context, const v8::Value* source, uint32_t kind);
// (…trusted_types.rs: what marks an object as a TrustedScript's)
extern "C" const uint8_t CSIM_TRUSTED_SCRIPT;

namespace {
// What is compiled (csp.rs): a string's text, a `Function`'s whose arguments are all TrustedScripts, a TrustedScript's, WebAssembly's.
constexpr uint32_t kText = 0, kTrustedArguments = 1, kTrustedScript = 2, kWasm = 3;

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

// The text of the TrustedScript `source` is, none for any other object: what an `eval` of one compiles.
v8::Local<v8::Value> trusted_text(v8::Local<v8::Value> source) {
  if (!source->IsObject() || source.As<v8::Object>()->InternalFieldCount() != 2) return {};
  auto object = source.As<v8::Object>();
  v8::Local<v8::Data> brand = object->GetInternalField(0);
  if (!brand->IsValue() || !brand.As<v8::Value>()->IsExternal()) return {};
  if (brand.As<v8::External>()->Value(v8::kExternalPointerTypeTagDefault) != &CSIM_TRUSTED_SCRIPT) return {};
  return object->GetInternalField(1).As<v8::Value>();
}

// (…`code_like` where every argument of a `Function` is an object made of a template of code, a TrustedScript)
v8::ModifyCodeGenerationFromStringsResult generated_code(v8::Local<v8::Context> context, v8::Local<v8::Value> source, bool code_like) {
  v8::Isolate* isolate = v8::Isolate::GetCurrent();
  v8::Local<v8::String> trusted;
  if (!source->IsString()) {
    v8::Local<v8::Value> text = trusted_text(source);
    if (text.IsEmpty()) return {true, {}};
    trusted = text.As<v8::String>();
  }
  v8::Local<v8::String> text = trusted.IsEmpty() ? source.As<v8::String>() : trusted;
  if (csim_codegen_blocked(isolate, *context, *text, !trusted.IsEmpty() ? kTrustedScript : code_like ? kTrustedArguments : kText)) return {false, {}};
  if (!names_import(isolate, text)) return {true, trusted};
  char maker[48];
  int length = std::snprintf(maker, sizeof maker, "\n//# csim-maker=%d", v8::StackTrace::CurrentScriptId(isolate));
  v8::Local<v8::String> tail;
  if (!v8::String::NewFromOneByte(isolate, reinterpret_cast<const uint8_t*>(maker), v8::NewStringType::kNormal, length).ToLocal(&tail)) return {true, trusted};
  return {true, v8::String::Concat(isolate, text, tail)};
}

bool wasm_code(v8::Local<v8::Context> context, v8::Local<v8::String> source) {
  return !csim_codegen_blocked(v8::Isolate::GetCurrent(), *context, *source, kWasm);
}
}  // namespace

// Have V8 take an object made of `source` as code (trusted_types.rs `trustedScriptObject`).
extern "C" void csim_set_code_like(const v8::ObjectTemplate* source) {
  local_of(source)->SetCodeLike();
}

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

// The `stack` of an error as the page sees it, the bindings' own frames left out (error_stacks.rs).
extern "C" int csim_frames_to_keep(v8::Isolate* isolate, int limit, bool in_microtask);
constexpr int kUnbroken = -1;   // (…its answer that is no number: error_stacks.rs `UNBROKEN`)
extern "C" void csim_set_preparing(v8::Isolate* isolate, bool preparing);

namespace {
constexpr std::string_view kBindings = "<snapshot>";   // (…the name of the script they are, rusty_racer's)
constexpr std::string_view kFrame = "\n    at ";

// Two private members of v8::TryCatch, which an explicit instantiation may name.
template <typename Member, typename Member::Type pointer>
struct Named {
  friend typename Member::Type named(Member) { return pointer; }
};
struct NextHandler {
  using Type = v8::TryCatch* v8::TryCatch::*;
  friend Type named(NextHandler);
};
struct HandlerFlags {
  using Type = uint8_t v8::TryCatch::*;
  friend Type named(HandlerFlags);
};
template struct Named<NextHandler, &v8::TryCatch::next_>;
template struct Named<HandlerFlags, &v8::TryCatch::flags_>;

// Whether a property's getter is asked by V8 itself, which reads a property for its own use with no message of what may be
// thrown (js-objects.cc `JSReceiver::GetDataProperty`), and nothing else of an isolate's does.
bool asked_by_v8(v8::Isolate* isolate) {
  v8::TryCatch here(isolate);
  const v8::TryCatch* asking = here.*named(NextHandler{});
  if (asking == nullptr) return false;
  here.SetCaptureMessage(false);
  return asking->*named(HandlerFlags{}) == here.*named(HandlerFlags{});
}

// How many of the frames on the stack, `most` at the most, hold `limit` of the page's, or — `unbroken` — those above the first
// of the bindings'.
int frames_holding(v8::Isolate* isolate, int limit, int most, bool unbroken) {
  constexpr int kWalked = 200;
  v8::HandleScope handles(isolate);
  auto trace = v8::StackTrace::CurrentStackTrace(isolate, std::min(most, kWalked), v8::StackTrace::kScriptName);
  auto bindings = v8::String::NewFromUtf8(isolate, kBindings.data(), v8::NewStringType::kInternalized, kBindings.size()).ToLocalChecked();
  int walked = 0;
  for (; walked < trace->GetFrameCount() && limit > 0; walked++) {
    // (…none at all for a script with no name: what the page evaluates, or a test does)
    auto script = trace->GetFrame(isolate, walked)->GetScriptName();
    if (script.IsEmpty() || !script->StrictEquals(bindings)) limit--;
    else if (unbroken) return walked;
  }
  return limit < most - walked ? walked + limit : most;
}

// `Error.stackTraceLimit`: its value in a field of an object of its own — or, asked by V8 as an error is made, how many frames to
// keep. V8 says of an error only what it kept, so the highest limit one of the realm was made under, in the other field, is the
// most of the page's any shows (`page_stack`); of one made under a lower limit no more are kept than hold that many.
constexpr int kLimit = 0, kHighest = 1;
void stack_trace_limit(v8::Local<v8::Name>, const v8::PropertyCallbackInfo<v8::Value>& info) {
  v8::Isolate* isolate = info.GetIsolate();
  auto holder = info.Data().As<v8::Object>();
  auto limit = holder->GetInternalField(kLimit).As<v8::Value>();
  info.GetReturnValue().Set(limit);
  if (!limit->IsNumber() || !asked_by_v8(isolate)) return;
  // (…as V8 makes an integer of it)
  double number = limit.As<v8::Number>()->Value();
  int asked = number >= INT_MAX ? INT_MAX : number > 0 ? static_cast<int>(number) : 0;
  auto queue = isolate->GetCurrentContext()->GetMicrotaskQueue();
  int kept = csim_frames_to_keep(isolate, asked, queue ? queue->IsRunningMicrotasks() : v8::MicrotasksScope::IsRunningMicrotasks(isolate));
  int highest = holder->GetInternalField(kHighest).As<v8::Value>().As<v8::Int32>()->Value();
  if (asked > highest) holder->SetInternalField(kHighest, v8::Integer::New(isolate, asked));
  if (kept == kUnbroken) {
    kept = frames_holding(isolate, asked, asked, true);
  } else if (kept > asked && asked < highest) {
    kept = frames_holding(isolate, asked, kept, false);
  }
  if (kept != asked) info.GetReturnValue().Set(kept);
}
void set_stack_trace_limit(v8::Local<v8::Name>, v8::Local<v8::Value> value, const v8::PropertyCallbackInfo<void>& info) {
  info.Data().As<v8::Object>()->SetInternalField(kLimit, value);
}

// Whether a line of V8's own text of a stack, after its `at `, is of the bindings' code: `name (<snapshot>:1:2)` or
// `<snapshot>:1:2` — and not code evaluated, a page's whatever `//# sourceURL` it has: `f (eval at g (…), <snapshot>:1:2)`.
bool bindings_line(std::u16string_view line) {
  if (line.ends_with(u')')) line.remove_suffix(1);
  for (int number = 0; number < 2; number++) {
    size_t colon = line.rfind(u':');
    if (colon == line.npos) return false;
    line = line.substr(0, colon);
  }
  if (line.size() < kBindings.size() || !std::equal(kBindings.begin(), kBindings.end(), line.end() - kBindings.size())) return false;
  line.remove_suffix(kBindings.size());
  return !line.ends_with(u", ");
}

// V8's own text of a stack of `frames` frames, without the bindings', and with `shown` of the page's at most: none where that
// is the text itself.
v8::MaybeLocal<v8::String> page_text(v8::Isolate* isolate, v8::Local<v8::String> whole, uint32_t frames, uint32_t shown) {
  std::u16string text(whole->Length(), u'\0');
  whole->WriteV2(isolate, 0, whole->Length(), reinterpret_cast<uint16_t*>(text.data()));
  // (…the last lines of it: the message before them may hold anything)
  std::u16string_view all = text;
  std::u16string mark(kFrame.begin(), kFrame.end());
  std::vector<std::u16string_view> lines;
  for (size_t end = all.size(); lines.size() < frames;) {
    size_t at = all.rfind(mark, end - 1);
    if (end == 0 || at == all.npos) break;
    lines.push_back(all.substr(at, end - at));
    end = at;
  }
  size_t head = all.size();
  for (auto line : lines) head -= line.size();
  std::u16string kept(all.substr(0, head));
  for (auto line = lines.rbegin(); line != lines.rend() && shown > 0; ++line) {
    if (bindings_line(line->substr(mark.size()))) continue;
    kept += *line;
    shown--;
  }
  if (kept.size() == text.size()) return {};
  return v8::String::NewFromTwoByte(isolate, reinterpret_cast<const uint16_t*>(kept.data()), v8::NewStringType::kNormal, static_cast<int>(kept.size()));
}

// The call sites V8 kept that are the page's own, `shown` of them at most.
v8::MaybeLocal<v8::Array> page_sites(v8::Isolate* isolate, v8::Local<v8::Context> context, v8::Local<v8::Array> sites, uint32_t shown) {
  auto asked = [&](v8::Local<v8::Object> site, const char* method) -> v8::Local<v8::Value> {
    v8::TryCatch caught(isolate);
    v8::Local<v8::Value> f, answer;
    if (!site->Get(context, v8::String::NewFromUtf8(isolate, method).ToLocalChecked()).ToLocal(&f) || !f->IsFunction()) return v8::Undefined(isolate);
    if (!f.As<v8::Function>()->Call(context, site, 0, nullptr).ToLocal(&answer)) return v8::Undefined(isolate);
    return answer;
  };
  auto bindings = v8::String::NewFromUtf8(isolate, kBindings.data(), v8::NewStringType::kNormal, kBindings.size()).ToLocalChecked();
  v8::LocalVector<v8::Value> kept(isolate);
  for (uint32_t i = 0; i < sites->Length() && kept.size() < shown; i++) {
    v8::Local<v8::Value> site;
    if (!sites->Get(context, i).ToLocal(&site)) return {};
    // (…code the page evaluated its own, whatever `//# sourceURL` it has)
    bool own = !site->IsObject() || !asked(site.As<v8::Object>(), "getScriptNameOrSourceURL")->StrictEquals(bindings) || asked(site.As<v8::Object>(), "isEval")->IsTrue();
    if (own) kept.push_back(site);
  }
  return v8::Array::New(isolate, kept.data(), kept.size());
}

// The context's fields its realm's Error and the holder of that one's limits are kept in, past those dom.rs gives it
// (`REALM_FIELD`).
constexpr int kErrorField = 4, kLimitsField = 5;

// The `stack` of `error`, which V8 kept `sites` of, as it is first read — as V8 makes it (messages.cc
// `ErrorUtils::FormatStackTrace`): what the realm's own `Error.prepareStackTrace` answers, where a page set one, else the
// error's text and a line for each. An exception goes on to whoever read it.
v8::MaybeLocal<v8::Value> page_stack(v8::Local<v8::Context> context, v8::Local<v8::Value> error, v8::Local<v8::Array> sites) {
  v8::Isolate* isolate = v8::Isolate::GetCurrent();
  v8::EscapableHandleScope handles(isolate);
  v8::Context::Scope entered(context);
  uint32_t shown = UINT32_MAX;
  // V8's own text, which a read within this one is answered with, as the page sees it: none where that is the text itself.
  auto stack = v8::String::NewFromUtf8Literal(isolate, "stack", v8::NewStringType::kInternalized);
  v8::Local<v8::Value> whole;
  auto formatted = [&] { return error->IsObject() && error.As<v8::Object>()->Get(context, stack).ToLocal(&whole); };
  auto own_text = [&]() -> v8::MaybeLocal<v8::String> {
    return whole->IsString() ? page_text(isolate, whole.As<v8::String>(), sites->Length(), shown) : v8::MaybeLocal<v8::String>();
  };
  v8::Local<v8::String> text;
  if (static_cast<int>(context->GetNumberOfEmbedderDataFields()) > kLimitsField) {
    shown = context->GetEmbedderDataV2(kLimitsField).As<v8::Object>()->GetInternalField(kHighest).As<v8::Value>().As<v8::Int32>()->Value();
    auto constructor = context->GetEmbedderDataV2(kErrorField).As<v8::Object>();
    v8::Local<v8::Value> prepare;
    if (!constructor->Get(context, v8::String::NewFromUtf8Literal(isolate, "prepareStackTrace", v8::NewStringType::kInternalized)).ToLocal(&prepare)) return {};
    if (prepare->IsFunction()) {
      v8::Local<v8::Array> own;
      if (!page_sites(isolate, context, sites, shown).ToLocal(&own)) return {};
      // (…the `stack` the function itself reads of it, too)
      if (own->Length() < sites->Length()) {
        if (!formatted()) return {};
        if (own_text().ToLocal(&text) && error.As<v8::Object>()->Set(context, stack, text).IsNothing()) return {};
      }
      v8::Local<v8::Value> args[] = {error, own}, prepared;
      csim_set_preparing(isolate, true);
      bool answered = prepare.As<v8::Function>()->Call(context, constructor, 2, args).ToLocal(&prepared);
      csim_set_preparing(isolate, false);
      if (!answered) return {};
      return handles.Escape(prepared);
    }
  }
  if (!formatted()) return {};
  if (own_text().ToLocal(&text)) return handles.Escape(text);
  return handles.Escape(whole);
}
}  // namespace

// Leave the bindings' frames out of the errors of `context`'s realm: its Error kept in the context, and that one's
// `stackTraceLimit`, the data property it was to every script, read through a getter V8 knows to have no side effect, which it
// asks too.
extern "C" void csim_hide_bindings(v8::Isolate* isolate, const v8::Context* context) {
  auto ctx = local_of(context);
  auto name = v8::String::NewFromUtf8Literal(isolate, "stackTraceLimit", v8::NewStringType::kInternalized);
  // (…the realm's Error by its prototype's: no page has run yet)
  auto prototype = v8::Exception::Error(v8::String::Empty(isolate)).As<v8::Object>()->GetPrototypeV2().As<v8::Object>();
  auto constructor = prototype->Get(ctx, v8::String::NewFromUtf8Literal(isolate, "constructor")).ToLocalChecked().As<v8::Object>();
  auto holder = v8::ObjectTemplate::New(isolate);
  holder->SetInternalFieldCount(2);
  auto value = holder->NewInstance(ctx).ToLocalChecked();
  auto limit = constructor->Get(ctx, name).ToLocalChecked();
  value->SetInternalField(kLimit, limit);
  value->SetInternalField(kHighest, limit->ToInt32(ctx).ToLocalChecked());
  constructor->SetNativeDataProperty(ctx, name, stack_trace_limit, set_stack_trace_limit, value, v8::None,
                                     v8::SideEffectType::kHasNoSideEffect).Check();
  ctx->SetEmbedderDataV2(kErrorField, constructor);
  ctx->SetEmbedderDataV2(kLimitsField, value);
  isolate->SetPrepareStackTraceCallback(page_stack);
}
