# frozen_string_literal: true

# A full collection of the session's isolate, for a spec that counts what a collection let go of, or holds that it kept
# something: the engine's (node_handle.rs `collectGarbage`), which takes no word of the V8 thread's native stack for a
# pointer into the C++ heap. rusty_racer's `low_memory_notification` does, and a stale word an earlier, deeper call left
# in a frame the collection runs under holds whatever node handle it points at alive, collection after collection —
# node_handle_spec kept one inert document's node in about one run of a thousand, under load. (It sweeps what it found
# dead before it returns, as a forced collection does: no count trails it.)
def collect_garbage(session)
  session.driver.browser.instance_variable_get(:@runtime).call('collectGarbage')
end
