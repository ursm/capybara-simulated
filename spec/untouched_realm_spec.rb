# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/https_app_host'
require_relative 'support/every_host_local'

# A session's reset leaves its page the initial about:blank, in a realm of its own; the first document visited after it
# is loaded into that realm where nothing has touched it (V8Runtime#reuse_untouched_realm), as into one made for it — so
# whatever a page can read of it is what it reads where the realm was thrown away, which any script run in between makes
# the driver do.
RSpec.describe 'the realm a session reset makes' do
  let(:type) { 'text/html' }
  let(:headers) { {} }
  # (…a page with work of its own still to run, as most are left)
  let(:body) { '<!doctype html><title>page</title><script>setInterval(() => {}, 50)</script>' }
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => type, **headers}, [body]] }) }

  def realms_made = session.driver.browser.instance_variable_get(:@runtime).ctx.generation

  # …how many realms the visit after a reset made, a script run on the about:blank between them or none.
  def visit_after_reset(url = '/', touched: false)
    session.visit(url)
    session.reset_session!
    session.execute_script('window.left = true; document.title = "left"') if touched
    before = realms_made
    session.visit(url)
    realms_made - before
  end

  it 'is the next document\'s' do
    expect(visit_after_reset).to eq(0)
    expect(session.title).to eq('page')
  end

  context 'with an animation of the last page still running' do
    let(:body) { '<!doctype html><title>page</title><style>@keyframes k { to { width: 9px } } p { animation: k 60s }</style><p>p</p>' }

    it 'is the next document\'s' do
      expect(visit_after_reset).to eq(0)
      expect(session.evaluate_script('document.getAnimations().map((a) => a.animationName)')).to eq(['k'])
    end
  end

  context 'with a window the last page opened' do
    let(:body) { '<!doctype html><title>page</title><script>if (!opener) open("/")</script>' }

    it 'is the next document\'s' do
      expect(visit_after_reset).to eq(0)
      expect(session.title).to eq('page')
    end
  end

  it 'is thrown away once a script has run in it' do
    expect(visit_after_reset(touched: true)).to eq(1)
    expect(session.evaluate_script('[typeof left, document.title]')).to eq(%w[undefined page])
  end

  it 'is the next document\'s once only' do
    visit_after_reset
    before = realms_made
    session.visit('/')
    expect(realms_made - before).to eq(1)
  end

  # (…the initial about:blank is in quirks mode, and no XML parse says which mode its document is in)
  context 'with an XML document' do
    let(:type) { 'application/xhtml+xml' }
    let(:body) { '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>page</title></head><body/></html>' }

    it 'holds it in no-quirks mode' do
      expect(visit_after_reset).to eq(0)
      expect(session.evaluate_script('document.compatMode')).to eq('CSS1Compat')
    end
  end

  it 'is made again where it cannot be told of its document' do
    session.visit('/')
    session.reset_session!
    runtime = session.driver.browser.instance_variable_get(:@runtime)
    allow(runtime).to receive(:tell_group).and_wrap_original do |tell, *args|
      allow(runtime).to receive(:tell_group).and_call_original
      raise 'refused'
    end
    before = realms_made
    expect { session.visit('/') }.to output(/could not be reused, making another: RuntimeError: refused/).to_stderr
    expect(realms_made - before).to eq(1)
    expect(session.title).to eq('page')
  end

  # (…its Window made without what a cross-origin isolated one has)
  context 'with a cross-origin isolated document', :every_host_local, :https do
    let(:headers) { {'cross-origin-opener-policy' => 'same-origin', 'cross-origin-embedder-policy' => 'require-corp'} }

    it 'is thrown away' do
      expect(visit_after_reset('https://a.test/')).to eq(1)
      expect(session.evaluate_script('[crossOriginIsolated, typeof SharedArrayBuffer]')).to eq([true, 'function'])
    end
  end
end
