# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# An attribute selector names a LOCAL name, in a namespace or in any (Selectors 4 §6.2): `[xlink|href]` matches the
# attribute an `xlink:href` was set as, `[*|foo]` one in any namespace — not the qualified name the element stores it
# under. The cascade files such a rule by that local name, and the ancestor filter rules a descendant selector out by
# it, so an element answering with its qualified names was never matched by either — a parsed `xlink:href` as much as
# a scripted one.
RSpec.describe 'namespaced attribute selectors' do
  it 'matches an attribute in a namespace by its local name' do
    html = <<~HTML
      <!DOCTYPE html>
      <style>
        @namespace xlink url(http://www.w3.org/1999/xlink);
        [xlink|href] { margin-left: 7px }
        [*|href] { padding-left: 4px }
        [xlink|href] .kid { margin-top: 3px }
        [*|foo="1"] { margin-right: 5px }
      </style>
      <div id="a"><span class="kid" id="kid">k</span></div>
      <div id="b">b</div>
      <svg><a id="p" xlink:href="#y"><text>p</text></a></svg>
      <script>
        document.getElementById('a').setAttributeNS('http://www.w3.org/1999/xlink', 'xlink:href', '#x');
        document.getElementById('b').setAttributeNS('urn:x', 'foo', '1');
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_script(<<~JS)
      (() => {
        const g = (id, p) => getComputedStyle(document.getElementById(id))[p];
        return [g('a', 'marginLeft'), g('a', 'paddingLeft'), g('kid', 'marginTop'), g('b', 'marginRight'), g('p', 'marginLeft')];
      })()
    JS
    expect(got).to eq(['7px', '4px', '3px', '5px', '7px'])
  end
end
