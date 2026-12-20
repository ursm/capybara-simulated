# frozen_string_literal: true

# Which example a worker was running when it died. A worker the engine aborts — V8's fatal out-of-memory, a SEGV —
# runs no hook and reports nothing: flatware only lists every spec file left unrun, the dead worker's and those it
# never got to alike. So, where `CSIM_SPEC_TRACE_DIR` names a directory (bin/ci-rspec makes one), each worker keeps
# the example it is starting in a file there named by its pid, and deletes the file when its run ends: whatever is left
# afterwards is a worker that never got there, and the example it was in.
#
# Loaded from `.rspec`, before flatware forks: config only, nothing that boots an engine (example_persistence.rb).
if (dir = ENV['CSIM_SPEC_TRACE_DIR'])
  RSpec.configure do |config|
    path = -> { File.join(dir, Process.pid.to_s) }

    config.before do |example|
      File.write path.(), "#{example.location} # #{example.full_description}\n"
    end

    config.after(:suite) do
      File.delete path.() if File.exist?(path.())
    end
  end
end
