# frozen_string_literal: true

# Regenerate the perf gate's baseline (spec/support/perf_baseline.yml) by
# running the workloads through the :simulated driver and recording their
# op-counts, instructions and walls. Run after an intended perf change — a win
# to lock in, or a conformance fix that legitimately shifts the figures — with
# the extension built by `rake compile`, then review the diff:
#
#   bundle exec ruby script/regen_perf_baseline.rb
#
# The op-counts are deterministic (machine-independent). Counts are re-measured
# a few times and required to agree, so a flaky counter can never be baked into
# a "hard" baseline.
#
# The instructions are this architecture's alone, another's figures being left
# as they are, and one still within the gate's tolerance is kept: the small
# changes of many commits then add up against one figure until they are seen,
# where a figure retaken each time would follow them. To retake one all the same
# (a small win to lock in), delete it from the file first.
#
# The walls only drive a warning, where the instructions can't be counted. They
# are retaken together (the gate compares two of them) as an instruction figure
# is, or where none can be.
$LOAD_PATH.unshift(File.expand_path('../lib', __dir__))

require_relative '../spec/support/perf_gate'

CONFIRM_RUNS = 3

# (…read first: a file left in conflict is no baseline, and holds figures this machine can't retake)
recorded = begin
  File.exist?(PerfGate::BASELINE_PATH) ? PerfGate.baseline : {}
rescue Psych::SyntaxError
  nil
end
abort "#{PerfGate::BASELINE_PATH} is no baseline: resolve its conflict first" unless recorded.is_a?(Hash)

runs   = Array.new(CONFIRM_RUNS) { PerfGate.capture.transform_values {|measured| measured.fetch('counts') } }
jitter = PerfGate::WORKLOADS.reject {|workload| runs.map {|run| run[workload] }.uniq.one? }
if jitter.any?
  jitter.each do |workload|
    warn "Refusing to write baseline: op-counts for #{workload} are NOT reproducible across runs."
    runs.each_with_index {|run, i| warn "  run #{i + 1}: #{run[workload].inspect}" }
  end
  warn 'A counter in COUNTS_JS jitters — drop it or make the workload deterministic before baselining.'
  exit 1
end

instructions = PerfGate::WORKLOADS.to_h {|workload| [workload, recorded.dig(workload, 'instructions_m') || {}] }

begin
  retaken = PerfGate.capture_instructions.reject {|workload, measured|
    actual = measured.fetch('instructions_m')
    held   = instructions[workload][PerfGate.architecture]
    kept   = held && PerfGate.instructions_held?(actual, held)

    instructions[workload] = instructions[workload].merge(PerfGate.architecture => actual) unless kept
    puts "#{workload}: #{actual} M instructions, #{held ? "#{PerfGate.off_by(actual, held)} from #{held} M" : 'none recorded'}: #{kept ? 'kept' : 'retaken'}"
    kept
  }
  walls = retaken.any? ? PerfGate.capture_walls : recorded
rescue InstructionCounter::Unavailable => e
  warn "No instructions counted, the recorded ones are kept: #{e.message}"
  walls = PerfGate.capture_walls
end

data = PerfGate::WORKLOADS.to_h {|workload|
  [
    workload,
    {
      'counts'         => runs.first[workload],
      'instructions_m' => instructions[workload],
      'wall'           => walls.fetch(workload).fetch('wall')
    }
  ]
}
File.write(PerfGate::BASELINE_PATH, data.to_yaml)

puts "wrote #{PerfGate::BASELINE_PATH}"
puts data.to_yaml
