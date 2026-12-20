# frozen_string_literal: true

module Capybara
  module Simulated
    # The values a CSIM_* switch is on for (`env_flag?`).
    ENV_FLAG_ON = %w[1 true on yes].freeze

    # A CSIM_* switch read as a boolean: on for `1`, `true`, `on` or `yes`, off for anything else — `0`, `false`, `off`,
    # `no` — and `default` where it is unset or empty, case and surrounding space ignored. Every boolean switch reads
    # through it (and the engine's, style.rs `CSIM_STYLE_VERIFY`, by the same rule), so `CSIM_X=0` turns none on.
    def self.env_flag?(name, default: false)
      value = ENV[name].to_s.strip.downcase
      value.empty? ? default : ENV_FLAG_ON.include?(value)
    end
  end
end
