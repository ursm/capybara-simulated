# frozen_string_literal: true

# Notes, in every layout golden, where Chrome's answer and Firefox's differ from it (spec/support/layout_golden.rb):
# runs the spec files that own goldens with `CSIM_LAYOUT_GOLDEN=browsers`, which compares as usual and then renders each
# compared page in headless Chrome and Firefox and rewrites the entry's `chrome` and `firefox` keys. Run it after
# recording goldens, and review the diff — a note that appears is a divergence a recording just accepted, and one that
# goes is a fix:
#
#   bundle exec ruby script/golden_vs_browsers.rb [spec/native_layout_block_spec.rb ...]
#
# The browsers are run from /usr/bin/google-chrome-stable and /usr/bin/firefox-bin, or from `CSIM_CHROME_BIN` and
# `CSIM_FIREFOX_BIN` where those are set.
specs = ARGV.empty? ? Dir['spec/fixtures/layout_golden/*.json'].map {|json| "spec/#{File.basename(json, '.json')}.rb" }.sort : ARGV
exec({'CSIM_LAYOUT_GOLDEN' => 'browsers'}, 'bundle', 'exec', 'rspec', *specs)
