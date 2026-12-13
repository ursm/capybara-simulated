# frozen_string_literal: true

# The specs are laid out in the fonts of spec/fonts/, under the rules of its fonts.conf, whatever the machine has
# installed: fontconfig reads the file this names as the native engine loads, and so do the Chrome and the Firefox a
# figure is measured in. (Only the specs: the driver sets an app's pages in the machine's own.)
# Config-only, as `.rspec` requires must be (spec/support/example_persistence.rb: FORK DISCIPLINE).
raise 'spec/support/fonts must load before the native engine, which reads the fonts as it loads' if defined?(Capybara::Simulated::Native)

ENV['FONTCONFIG_FILE'] = File.expand_path('../fonts/fonts.conf', __dir__)
