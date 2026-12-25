# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The last thing a document's load waited for being a frame a script removes, the load comes before that script goes on:
# over HTML, whose "completely finish loading" is queued as a task ("the end": "Queue a global task on the DOM manipulation
# task source …"). Chrome 159 and Firefox 162, 2026-12-25.
RSpec.describe 'a frame removed that held the load' do
  # What `script` logs, run once the page is parsed, its frame `f` waiting for its document.
  def log_of(body, script)
    session = simulated_session(lambda {|env|
      if env['PATH_INFO'] == '/slow'
        sleep 0.3
        next [200, {'content-type' => 'text/html'}, ['slow']]
      end

      [200, {'content-type' => 'text/html'}, [<<~HTML]]
        <!DOCTYPE html><meta charset=utf-8><script>
          window.L = [];
          addEventListener('load', () => L.push('load'));
          const state = () => document.readyState;
        </script>#{body}<script>setTimeout(() => { #{script}; L.push(state()); }, 50);</script>
      HTML
    })
    session.visit '/'
    session.evaluate_async_script('setTimeout(arguments[0], 500)')
    session.evaluate_script('L')
  end

  {
    '`remove()`'        => 'f.remove()',
    '`innerHTML`'       => "d.innerHTML = '<b>x</b>'; L.push(d.childNodes.length)",
    '`replaceWith()`'   => "f.replaceWith(document.createElement('p'))"
  }.each do |name, script|
    it "lets it go at once: #{name}" do
      expect(log_of('<div id=d><iframe id=f src="/slow"></iframe></div>', script)).to eq(['load', *([1] if name == '`innerHTML`'), 'complete'])
    end
  end

  # (…moved, its navigable is another)
  it 'lets it go before a move returns' do
    expect(log_of('<iframe id=f src="/slow"></iframe>', 'document.body.append(f)')).to eq(%w[load complete])
  end

  # (…a written frame's document's once that event is over, whose container's follows it there and then too: Chrome; Firefox both
  # as `close()` is over)
  it "lets a written document's go, and its container's, as its DOMContentLoaded listener removes the last frame of it" do
    write = <<~JS
      const g = document.body.appendChild(document.createElement('iframe')), e = g.contentDocument;
      g.onload = () => L.push('container');
      e.open();
      g.contentWindow.L = L;
      e.write('<script>onload = () => L.push("written"); document.addEventListener("DOMContentLoaded", () => { k.remove(); L.push("removed") })<\\/script><iframe id=k src="/slow"></iframe>');
      L.length = 0;
      e.close()
    JS
    expect(log_of('', write)).to eq(%w[removed written container complete])
  end

  # (…to another document's tree, by that one's method)
  it "lets it go before another realm's method that took it returns" do
    move = "const g = document.body.appendChild(document.createElement('iframe')); g.contentDocument.body.append(f)"
    expect(log_of('<iframe id=f src="/slow"></iframe>', move)).to eq(%w[load complete])
  end

  it 'lets it go before a script put in its place runs' do
    replace = "const s = document.createElement('script'); s.textContent = 'L.push(`script`)'; f.replaceWith(s)"
    expect(log_of('<iframe id=f src="/slow"></iframe>', replace)).to eq(%w[load script complete])
  end

  # (…Chrome fires it after the call, Firefox in it: as the text has it, a task)
  it "lets it go after a range's method that took it out" do
    surround = "const r = new Range(); r.selectNode(f); addEventListener('load', () => { d.innerHTML = '<b>x</b>' }); r.surroundContents(document.createElement('p'))"
    expect(log_of('<div id=d><iframe id=f src="/slow"></iframe></div>', surround)).to eq(%w[interactive load])
  end

  it 'lets it go through the frames around it' do
    frame = '<iframe id=f onload="L.push(`frame`)" srcdoc="<script>addEventListener(`load`, () => parent.L.push(`inner`))</script><iframe id=x src=/slow></iframe>"></iframe>'
    expect(log_of(frame, "f.contentDocument.getElementById('x').remove()")).to eq(%w[inner frame load complete])
  end

  # (…whose request is yet to be made as the frame goes)
  {
    '`replaceWith()`' => "const i = document.createElement('img'); i.src = '/slow'; f.replaceWith(i)",
    '`innerHTML`'     => "d.innerHTML = '<img src=/slow>'"
  }.each do |name, script|
    it "keeps it for an image put in its place: #{name}" do
      expect(log_of('<div id=d><iframe id=f src="/slow"></iframe></div>', script)).to eq(%w[interactive load])
    end
  end

  it 'keeps it for another frame, or an image, still loading' do
    expect(log_of('<iframe id=f src="/slow"></iframe><iframe src="/slow"></iframe>', 'f.remove()')).to eq(%w[interactive load])
    expect(log_of('<iframe id=f src="/slow"></iframe><img src="/slow">', 'f.remove()')).to eq(%w[interactive load])
  end
end
