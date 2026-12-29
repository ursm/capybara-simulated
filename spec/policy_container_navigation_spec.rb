# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# Which documents' content security policies a navigation comes under (HTML "policy container"): Chrome 159 and Firefox 162
# both, 2026-12-30.
RSpec.describe 'the policy container of a navigation' do
  let(:pages)   { {} }
  let(:session) {
    simulated_session(->(env) {
      body, policy = pages.fetch(env['PATH_INFO'], ['', nil])
      [200, {'content-type' => 'text/html', 'content-security-policy' => policy}.compact, ["<!doctype html><meta charset=utf-8>#{body}"]]
    })
  }

  def settle = session.evaluate_async_script('setTimeout(arguments[0], 100)')

  # (…the entry's, as an about:blank or a data: document's: HTML keeps it for those alone, "requires storing the policy
  # container in history" — `blob:` is no such URL in the text)
  it "of a blob: document gone back to is that of the document that navigated to it still" do
    pages['/strict'] = [<<~'HTML', "script-src 'nonce-a'"]
      <script nonce=a>
        const parts = [' nonce=a>parent.ran.push("nonce")', '>parent.ran.push("none")'].map((script) => `<script${script}</${'script'}>`);
        parent.frames[0].location = URL.createObjectURL(new Blob(parts, {type: 'text/html'}));
      </script>
    HTML
    pages['/'] = ['<script>ran = []</script><iframe src=/blank></iframe><iframe src=/strict></iframe>']
    session.visit '/'
    settle
    session.execute_script("frames[0].location = '/away'")
    settle
    session.execute_script('history.back()')
    settle
    expect(session.evaluate_script('ran')).to eq(%w[nonce nonce])
  end

  # (…the initiator's, whose document submits the form, not that of the page the frames are in)
  it "of a data: URL a form is submitted to in another frame is the form's document's" do
    pages['/form'] = ["<form action=\"data:text/html,<script>parent.postMessage('ran','*')</script>\" method=post target=other></form><script nonce=a>onload = () => setTimeout(() => document.forms[0].submit(), 0)</script>", "script-src 'nonce-a'"]
    pages['/']     = ["<script>ran = []; onmessage = (e) => ran.push(e.data)</script><iframe name=other src=/blank></iframe><iframe src=/form></iframe>"]
    session.visit '/'
    settle
    expect(session.evaluate_script('ran')).to eq([])
  end

  # (…HTML asks the source's policy alone, whatwg/html#4651)
  it "is the target's too, for a javascript: URL" do
    pages['/strict'] = ["<script nonce=a>addEventListener('securitypolicyviolation', (e) => parent.told.push([e.effectiveDirective, e.blockedURI]))</script>", "script-src 'nonce-a'"]
    pages['/']       = ['<script>ran = []; told = []</script><iframe src=/strict></iframe><iframe src=/lax></iframe>']
    session.visit '/'
    session.execute_script("for (let i = 0; i < 2; i++) frames[i].location = `javascript:void parent.ran.push(${i})`")
    settle
    expect(session.evaluate_script('[ran, told]')).to eq([[1], [%w[script-src-elem inline]]])
  end
end
