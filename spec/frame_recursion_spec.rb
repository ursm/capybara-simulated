# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A frame whose `src` names a document two navigables above it have — its own document's and an ancestor's, their
# fragments aside — navigates nowhere as its attributes are processed (frame_navigation.rs `src_nested`): it keeps the
# document it has, fires no `load`, and leaves a navigation under way to go on. Two, over HTML on purpose, whose "shared
# attribute processing steps for iframe and frame elements" step 3 stops at one ("If the document's node navigable has an
# inclusive ancestor navigable whose active document's URL equals url with exclude fragments set to true, then return
# null"): Chrome and Firefox let a page frame itself once. A reload or a navigation from within is no attribute
# processing, and an `src` that matches about:blank is not asked: an iframe in an about:blank document would never load.
# Every figure both Chrome 159's and Firefox 162's, measured 2026-12-24.
RSpec.describe 'a frame of a document above it' do
  let(:requests) { [] }
  let(:pages) { {} }
  let(:session) {
    simulated_session(lambda {|env|
      requests << env['PATH_INFO']
      body = pages.fetch(env['PATH_INFO']) { env['PATH_INFO'].start_with?('/other') ? '<p>other' : '' }
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body><script>window.loads = []</script>#{body}"]]
    })
  }

  # The URLs of the frames' documents, a frame's own frames' in an array after it.
  def frames
    session.evaluate_script(<<~JS)
      (function urls(w) {
        return Array.from(w.document.querySelectorAll('iframe, object'), (f) => [f.contentDocument.URL.replace('http://www.example.com', ''), ...urls(f.contentWindow)]);
      })(window)
    JS
  end

  {
    'by its own URL'                       => ['/self', '/self'],
    'by its URL and a fragment'            => ['/self#x', '/self#x'],
    'by a fragment alone'                  => ['#x', '/self#x']
  }.each do |how, (src, url)|
    it "loads in a page that frames itself #{how}, and in that one no more" do
      pages['/self'] = %(<iframe src="#{src}" onload="loads.push('load')"></iframe>)
      session.visit '/self'
      expect(frames).to eq([[url, ['about:blank']]])
      expect(requests).to eq(['/self', '/self'])
      expect(session.evaluate_script('[loads, frames[0].loads]')).to eq([['load'], []])
    end
  end

  it 'stops as many levels down where pages frame each other' do
    pages.merge!('/self' => '<iframe src="/b"></iframe>', '/b' => '<iframe src="/self"></iframe>')
    session.visit '/self'
    expect(frames).to eq([['/b', ['/self', ['/b', ['about:blank']]]]])
    expect(requests).to eq(['/self', '/b', '/self', '/b'])
  end

  it 'counts the documents above it alone, not the one it has' do
    pages['/self'] = '<iframe src="/other"></iframe>'
    session.visit '/self'
    session.execute_script("document.querySelector('iframe').src = '/self'")
    expect(poll_until { frames == [['/self', ['/other']]] }).to be(true)
    expect(requests).to eq(['/self', '/other', '/self', '/other'])
  end

  # In the frame of a page `/` that frames itself, where its URL is refused.
  def in_the_inner_page(&)
    session.visit '/'
    session.execute_script("document.body.append(Object.assign(document.createElement('iframe'), {src: '/'}))")
    poll_until { frames == [['/']] }
    session.within_frame(0, &)
  end

  it 'leaves the document it has, or the navigation under way, as they are' do
    in_the_inner_page do
      session.execute_script(<<~JS)
        window.add = (id, src) => { const f = document.createElement('iframe'); f.id = id; f.src = src; f.onload = () => loads.push(id + ' ' + f.contentDocument.URL.slice(-6)); document.body.append(f); return f; };
        const pending = add('pending', '/other');
        pending.src = '/';
        const loaded = add('loaded', '/other');
        loaded.onload = () => {
          loads.push('loaded');
          loaded.onload = () => loads.push('reloaded');
          loaded.contentWindow.onbeforeunload = () => loads.push(window.reloading ? 'beforeunload' : 'beforeunload of src');
          loaded.src = '/#y';
          setTimeout(() => { window.reloading = true; loaded.contentWindow.location.reload(); }, 50);
        };
        const blank = document.body.appendChild(document.createElement('iframe'));
        const inner = blank.contentDocument.createElement('iframe');
        inner.src = 'about:blank#x';
        inner.onload = () => loads.push('about:blank#x');
        blank.contentDocument.body.append(inner);
      JS
      got = poll_until { v = session.evaluate_script('loads'); v.include?('reloaded') ? v : nil }
      expect(got).to contain_exactly('pending /other', 'about:blank#x', 'loaded', 'beforeunload', 'reloaded')
    end
  end

  # (…a frame given its `src` while in no document is refused as it is inserted, and stays so for a build made on a read
  # after its ancestors' URLs moved)
  it 'is refused as it is inserted, whatever its src was before' do
    in_the_inner_page do
      session.execute_script(<<~JS)
        const f = document.createElement('iframe');
        f.src = '/other';
        f.src = '/';
        f.onload = () => loads.push('load');
        document.body.append(f);
        history.pushState(null, '', '/elsewhere');
      JS
      expect(session.evaluate_script('[document.querySelector("iframe").contentDocument.URL, loads]')).to eq(['about:blank', []])
      expect(requests).to eq(['/', '/'])
    end
  end
end
