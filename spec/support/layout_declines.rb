# frozen_string_literal: true

require 'json'

# What the Rust walk declined on a driver's page and in every realm of its isolate — its frames', nested ones too, and
# its same-isolate pop-ups' — by reason, or nil: each realm asked by the host. A page it declines is laid out as its root
# alone, which a test reading a box at the root would never notice, so every session a spec built is asked at its end
# (session_teardown.rb), and every WPT crashtest (wpt_runner.rb).
module LayoutDeclines
  def self.of(driver)
    runtime = driver.browser.instance_variable_get(:@runtime)
    all     = Hash.new(0)
    [0, *runtime.frame_realm_ids].each do |id|
      stats = runtime.realm_call(id, 'nativeLayoutStats') rescue nil
      (stats && stats['rustFellBack'] || {}).each {|reason, n| all[reason] += n.to_i }
    end
    all.empty? ? nil : all.to_h.to_json
  end
end
