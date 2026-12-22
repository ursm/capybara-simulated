# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/idl_coverage'
require_relative 'support/session_teardown'

RSpec.describe 'WebIDL existence coverage' do
  let(:app) {
    ->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><html><body></body></html>']] }
  }
  let(:session) { simulated_session(app) }

  before { session.visit '/' }

  IdlCoverage::PROBES.each_key do |interface|
    context "#{interface}" do
      let(:surface) { IdlCoverage::SURFACE[interface] }
      let(:allowlisted) { Array(IdlCoverage::KNOWN_GAPS[interface]) }

      it 'is described in the IDL surface' do
        expect(surface).not_to be_nil,
          "#{interface} not found in idl_members.json — regenerate via script/gen_idl_surface.mjs"
      end

      it 'exposes every IDL member (or lists it as a known gap)' do
        skip 'no IDL surface' unless surface

        missing    = IdlCoverage.missing(session, interface)
        new_gaps   = missing - allowlisted
        stale_gaps = allowlisted - missing

        expect(new_gaps).to be_empty,
          "#{interface}: IDL members missing and not allowlisted (implement, or add to " \
          "spec/support/idl_known_gaps.yml): #{new_gaps.sort.join(', ')}"

        expect(stale_gaps).to be_empty,
          "#{interface}: allowlisted as a gap but now PRESENT — remove from " \
          "spec/support/idl_known_gaps.yml: #{stale_gaps.sort.join(', ')}"
      end
    end
  end
end

RSpec.describe 'WebIDL per-interface ownership (members not leaked across interfaces)' do
  let(:app) {
    ->(_env) { [200, {'content-type' => 'text/html'}, ['<!doctype html><html><body></body></html>']] }
  }
  let(:session) { simulated_session(app) }

  before { session.visit '/' }

  it "interface-specific members are absent on a bare <#{IdlCoverage::CONTROL_TAG}> (or listed as a known leak)" do
    want_absent = IdlCoverage.interface_specific_members
    js = <<~JS
      (() => {
        const el = document.createElement('#{IdlCoverage::CONTROL_TAG}');
        return #{want_absent.to_json}.filter((n) => n in el);
      })()
    JS
    leaked = Array(session.evaluate_script(js)).sort
    allow  = IdlCoverage::LEAKED_ALLOW.sort

    new_leaks = leaked - allow
    stale     = allow  - leaked

    expect(new_leaks).to be_empty,
      "interface-specific members leaked onto <#{IdlCoverage::CONTROL_TAG}> — relocate each to its owning " \
      "interface prototype, or add to spec/support/idl_leaked_members.yml: #{new_leaks.join(', ')}"

    expect(stale).to be_empty,
      "members allowlisted as leaked but now correctly absent — remove from " \
      "spec/support/idl_leaked_members.yml: #{stale.join(', ')}"
  end
end
