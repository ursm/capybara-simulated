# frozen_string_literal: true

# What work costs in instructions run in user space, by the CPU's own count: the driver's threads, V8's compiler and
# collector on theirs, Ruby's own. Unlike a clock's, the figure is the work's alone — not the machine's speed, nor what
# else runs on it (perf_gate.rb has the spreads measured).
#
# It is Linux's `perf_event_open`, reached by `Kernel#syscall`: no gem, no `perf` installed. Many a machine has none to
# give — another OS, a kernel that lets no unprivileged process count (`kernel.perf_event_paranoid` above 2, as Ubuntu
# sets it), a container's seccomp filter, a virtual machine without the CPU's counters — so `open` raises
# `Unavailable`, whose message says which.
class InstructionCounter
  class Unavailable < StandardError; end

  # The call's number, for each architecture.
  PERF_EVENT_OPEN = {'x86_64' => 298, 'aarch64' => 241}.freeze

  # `struct perf_event_attr` as its first version had it, 64 bytes: PERF_TYPE_HARDWARE, its size,
  # PERF_COUNT_HW_INSTRUCTIONS, no sampling, a read that gives the time the count was wanted and the time it ran beside
  # it, and the bits `inherit` (the threads made from here on), `exclude_kernel` and `exclude_hv`.
  ATTRIBUTES = [0, 64, 1, 0, 0, 0b11, 1 << 1 | 1 << 5 | 1 << 6, 0, 0, 0].pack('L2Q5L2Q').freeze

  # (…closed as a child process execs)
  PERF_FLAG_FD_CLOEXEC = 8

  # A counter for every thread there is, each taking in the threads that one starts: whichever ran before this one was
  # opened — V8's workers, where another spec has made a page already — is counted too.
  def self.open
    number = PERF_EVENT_OPEN[Gem::Platform.local.cpu] if Gem::Platform.local.os == 'linux'
    raise Unavailable, "no perf_event_open known for #{RUBY_PLATFORM}" unless number
    raise Unavailable, 'this Ruby has no Kernel#syscall' unless respond_to?(:syscall, true)

    new(Dir.children('/proc/self/task').filter_map {|thread| open_thread(number, thread.to_i) })
  end

  def self.open_thread(number, thread)
    attributes = [ATTRIBUTES].pack('P').unpack1('J')
    IO.for_fd(syscall(number, attributes, thread, -1, -1, PERF_FLAG_FD_CLOEXEC))
  rescue Errno::ESRCH
    nil # (…a thread that has ended since it was listed)
  rescue SystemCallError => e
    raise Unavailable, "perf_event_open: #{e.message} (kernel.perf_event_paranoid is #{paranoid})"
  end
  private_class_method :open_thread

  def self.paranoid
    File.read('/proc/sys/kernel/perf_event_paranoid').strip
  rescue SystemCallError
    'unknown'
  end
  private_class_method :paranoid

  def initialize(events)
    @events = events
  end

  # The instructions the block takes.
  def count
    before = read
    yield
    after  = read

    instructions, wanted, ran = after.zip(before).map {|now, was| now - was }
    # (…a virtual machine may open a counter that never moves; other counters in use may take turns with this one, and a
    # CPU of two kinds of core counts on one of them alone)
    raise Unavailable, 'the counter stands still' unless instructions.positive?
    raise Unavailable, "the counter ran for #{ran} ns of #{wanted} only" if ran < wanted

    instructions
  end

  def close
    @events.each(&:close)
  end

  private

  def read
    @events.map {|event| event.sysread(24).unpack('Q3') }.transpose.map(&:sum)
  end
end
