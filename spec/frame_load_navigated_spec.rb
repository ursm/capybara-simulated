# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A container's `load` is the end of the load of the document its frame has (HTML "completely finish loading"): a navigation
# the handlers of that document's own `load` begin has another after it, and takes none of it away — and the page's `load`
# waits for both. Chrome 159 and Firefox 162 alike (2026-12-27).
RSpec.describe "a container's load, its frame navigated by the load's own handlers" do
  let(:pages) {
    {
      '/next' => "<script>L('g'); addEventListener('load', () => L('gl'))</script>",
      '/mid'  => "<script>addEventListener('load', () => L('mid'))</script>#{frame}"
    }
  }
  let(:requests) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      path = env['PATH_INFO']
      requests << path
      next [204, {}, []] if path == '/none'
      # (…200 ms, 400 ms)
      sleep path[/\d+/].to_i / 1000.0
      next [200, {'content-type' => 'image/svg+xml'}, ['<svg xmlns="http://www.w3.org/2000/svg"/>']] if path.start_with?('/image')

      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><script>window.log = []; window.L = (s) => { top.log.push(s); }</script>#{pages.fetch(path)}"]]
    })
  }
  let(:frame) { %(<iframe src="/frame" onload="L('c')"></iframe>) }

  # What the page logs, its frame's `load` handler running `run`.
  def log_of(run, page = "<script>onload = () => L('page')</script>#{frame}")
    pages['/frame'] = "<script>L('f'); addEventListener('load', () => { L('l'); #{run}; L('m'); })</script>"
    pages['/']      = page
    session.visit '/'
    session.evaluate_async_script('setTimeout(() => arguments[0](log), 100)')
  end

  next_document = %w[f l m c g gl c page]
  {
    "frameElement.src = '/next'"                             => next_document,
    "location.href = '/next'"                                => next_document,
    "queueMicrotask(() => { frameElement.src = '/next' })"   => next_document,
    "frameElement.srcdoc = '<script>top.L(1)</' + 'script>'" => ['f', 'l', 'm', 'c', 1, 'c', 'page'],
    "frameElement.src = 'about:blank'"                       => %w[f l m c c page],
    "frameElement.src = '/none'"                             => %w[f l m c page],
    "frameElement.src = '/next'; const [f, p] = [frameElement, frameElement.parentNode]; f.remove(); p.append(f)" => %w[f l g gl c page],
    'frameElement.remove()'                                  => %w[f l page]
  }.each do |run, expected|
    it "comes before the next document, after #{run}" do
      expect(log_of(run)).to eq(expected)
    end
  end

  it 'comes so in a frame a script inserts, and in a frame in a frame' do
    inserted = "<script>onload = () => { L('page'); const f = document.createElement('iframe'); f.src = '/frame'; f.onload = () => L('c'); document.body.append(f); }</script><body>"
    expect(log_of("frameElement.src = '/next'", inserted)).to eq(%w[page f l m c g gl c])
    nested = "<script>onload = () => L('page')</script><iframe src=\"/mid\" onload=\"L('outer')\"></iframe>"
    expect(log_of("frameElement.src = '/next'", nested)).to eq(%w[f l m c g gl c mid outer page])
  end

  # …but a form's, which HTML "plan to navigate" queues with no navigation begun: the page's `load` waits for none the frame's
  # own document submits as it loads, and for one it submitted as it was parsed, or the page into a frame still to load.
  it "comes with the page's behind it, before a form's submission by the frame" do
    form = "const form = document.createElement('form'); form.action = '/next'; document.body.append(form); form.submit()"
    expect(log_of(form)).to eq(%w[f l m c page g gl c])
    pages['/frame'] = "<script>L('f'); addEventListener('DOMContentLoaded', () => { #{form} }); addEventListener('load', () => L('l'))</script>"
    session.visit '/'
    expect(session.evaluate_async_script('setTimeout(() => arguments[0](log), 100)')).to eq(%w[f page g gl c])
    pages['/frame'] = "<form action=\"/next\"></form><script>L('f'); document.forms[0].submit()</script>"
    session.visit '/'
    expect(session.evaluate_script('log')).to eq(%w[f g gl c page])
    submitted = "<script>onload = () => L('page')</script>#{frame.sub('<iframe', '<iframe name="frame"')}" \
                '<form action="/next" target="frame"></form><script>document.forms[0].submit()</script>'
    expect(log_of('', submitted)).to eq(%w[g gl c page])
  end

  # …none where its document had yet to load, a listener of its `DOMContentLoaded` navigating it.
  it "is the next document's alone where the one navigated had yet to load" do
    pages['/frame'] = "<script>L('f'); addEventListener('DOMContentLoaded', () => { frameElement.src = '/next' })</script>"
    pages['/']      = "<script>onload = () => L('page')</script>#{frame}"
    session.visit '/'
    expect(session.evaluate_script('log')).to eq(%w[f g gl c page])
  end

  # …and the page, an image of its still to come, waits for the navigation the frame goes on to after a form's that made no
  # document: a 204, one a `navigate` listener canceled.
  {
    '/none' => '',
    '/next' => "navigation.addEventListener('navigate', (e) => e.preventDefault(), {once: true});"
  }.each do |action, script|
    {
      'location' => "location.href = '/slow400'",
      'a link'   => "const a = document.createElement('a'); a.href = '/slow400'; a.click()"
    }.each do |what, navigates|
      it "comes ahead of the page's by #{what}, a form's to #{action} come to nothing" do
        pages['/slow400'] = "<script>L('slow'); addEventListener('load', () => L('sl'))</script>"
        pages['/frame']   = <<~HTML
          <form action="#{action}"></form>
          <script>
            #{script}
            addEventListener('DOMContentLoaded', () => {
              document.forms[0].submit();
              setTimeout(() => { #{navigates} }, 40);
            });
          </script>
        HTML
        pages['/'] = "<script>onload = () => L('page')</script>#{frame}<img src=\"/image200\">"
        session.visit '/'
        expect(session.evaluate_script('log').last(4)).to eq(%w[slow sl c page])
      end
    end
  end

  # …and a form's asks `beforeunload` before the page's load, where that waits for something else.
  it "has a form's `beforeunload` asked before the load of a page that waits for an image" do
    pages['/frame'] = <<~HTML
      <form action="/next"></form><img src="/image200">
      <script>
        addEventListener('beforeunload', () => L('asked ' + parent.document.readyState));
        addEventListener('DOMContentLoaded', () => document.forms[0].submit());
      </script>
    HTML
    pages['/'] = "<script>onload = () => L('page')</script>#{frame}"
    session.visit '/'
    expect(session.evaluate_script('log').first(2)).to eq(['asked interactive', 'page'])
  end

  # (…Firefox; Chrome's frame has no load of its own)
  it "follows the frame's document's own, before the page's, where it submits a form to a `mailto:` URL" do
    pages['/frame'] = <<~HTML
      <form action="mailto:a@b.example" method="post"></form>
      <script>addEventListener('DOMContentLoaded', () => document.forms[0].submit()); addEventListener('load', () => L('l'))</script>
    HTML
    pages['/'] = "<script>onload = () => L('page')</script>#{frame}"
    session.visit '/'
    expect(session.evaluate_script('log')).to eq(%w[l c page])
  end

  # A frame's first request is on its way as another frame's script submits a form to it.
  it 'requests the first document of a frame another frame submits a form to' do
    pages['/frame'] = "<form action=\"/next\" target=\"other\"></form><script>document.forms[0].submit()</script>"
    pages['/mid']   = "<script>L('mid')</script>"
    pages['/']      = "#{frame}<iframe name=\"other\" src=\"/mid\" onload=\"L('o')\"></iframe>"
    session.visit '/'
    expect(session.evaluate_script('log')).to eq(%w[c g gl o])
    expect(requests).to eq(%w[/ /frame /mid /next])
  end

  # HTML "process the iframe attributes": a `srcdoc` takes precedence of a `src`, whatever becomes of that one.
  it 'comes again as `srcdoc` is set, to the value it had too, not as the `src` beside it changes' do
    pages['/'] = "<iframe id=\"i\" srcdoc=\"doc\" onload=\"L('c')\"></iframe>"
    session.visit '/'
    {
      "i.src = '/next'"          => [],
      "i.removeAttribute('src')" => [],
      'i.srcdoc = i.srcdoc'      => %w[c]
    }.each do |run, expected|
      session.execute_script("log.length = 0; #{run}")
      expect([run, session.evaluate_async_script('setTimeout(() => arguments[0](log), 100)')]).to eq([run, expected])
    end
    expect(requests).to eq(%w[/])
  end
end
