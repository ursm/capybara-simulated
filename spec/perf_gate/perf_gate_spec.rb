# frozen_string_literal: true

require_relative '../support/perf_gate'

# Performance regression gate: fixed workloads held to a recorded baseline by their
# deterministic op-counts and their instructions (or, uncounted, their wall time, which only warns). See
# spec/support/perf_gate.rb for the rationale and the regen command. Tagged
# :perf so the flatware pool skips it (CI runs it alone in its own job).
RSpec.describe 'perf gate', :perf do
  PerfGate.install(self)
end
