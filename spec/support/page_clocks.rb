# frozen_string_literal: true

# What a spec of the clock itself can hold `Date` and `performance.now()` to on a busy machine: they count the real time a
# page's scripts run for beside the virtual clock, and a script the machine stops anywhere has run for as long as it was
# stopped. So two clocks are compared by a reading of the one between two of the other, and what they count beside the
# virtual clock with the real time they can have.
module PageClocks
  # JavaScript that defines `apart(read, own)`, how many ms what `read` reads is before (< 0) or after two readings of `own`
  # taken round it: 0 where it is between them.
  APART = <<~JS
    const apart = (read, own) => {
      const from = own(), at = read(), to = own();
      return at < from ? at - from : Math.max(at - to, 0);
    };
  JS

  # A lambda that tells the real time, in ms, `session`'s scripts have been called for since: the longest a page with no
  # worker can have run any. The time between the calls, the test's own, is not in it.
  def time_in_scripts(session)
    spent = 0
    %i[execute_script evaluate_script].each do |name|
      allow(session).to receive(name).and_wrap_original do |original, *args|
        began = Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond)
        original.call(*args)
      ensure
        spent += Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond) - began
      end
    end
    -> { spent }
  end
end

RSpec.configure do |config|
  config.include PageClocks
end
