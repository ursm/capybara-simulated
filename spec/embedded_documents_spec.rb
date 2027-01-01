# frozen_string_literal: true

require 'capybara/simulated'
require 'tmpdir'
require_relative 'support/every_host_local'
require_relative 'support/poll_until'
require_relative 'support/raster'
require_relative 'support/session_teardown'

# What an `<object>` and an `<embed>` show of the resource they name (HTML §4.8.6, §4.8.7; ext/csim_native/src/plugins.rs):
# a document in a content navigable of the element's, as a frame's; an image; or — an `<object>`'s — its fallback content.
# The figures are the ones Chrome 159 and Firefox 161 both have, where the example does not say otherwise.
RSpec.describe 'embedded documents' do
  include PollUntil

  png = File.binread(File.expand_path('wpt/common/square.png', __dir__))
  svg = '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60"><rect width="120" height="60" fill="#00a000"/></svg>'

  let(:requests) { [] }
  # …`/<kind>`, its Content-Type and its body.
  let(:resources) {
    {
      '/html'   => ['text/html', '<!doctype html><meta charset=utf-8><title>kid</title><body style="margin:0;background:#00a000"><p id=p>kid</p><a href="/other">next</a><input id=i>'],
      '/other'  => ['text/html', '<!doctype html><meta charset=utf-8><title>other</title><p>other'],
      '/text'   => ['text/plain', 'plain'],
      '/xml'    => ['text/xml', '<root/>'],
      '/svg'    => ['image/svg+xml', svg],
      '/png'    => ['image/png', png],
      '/broken' => ['image/png', 'no image'],
      '/pdf'    => ['application/pdf', '%PDF-1.4'],
      '/zip'    => ['application/zip', "PK\x03\x04"],
      '/bytes'  => ['application/octet-stream', png]
    }
  }
  let(:page_headers) { {} }
  let(:body) { '<body>' }
  let(:session) {
    Capybara.register_driver(:sim_embedded) {|a| Capybara::Simulated::Driver.new(a, viewport: [800, 600]) }
    simulated_session(lambda {|env|
      requests << env['PATH_INFO']
      query = Rack::Utils.parse_query(env['QUERY_STRING'])
      type, content = resources[env['PATH_INFO']]
      next [200, {'content-type' => 'text/html', **page_headers}, ["<!doctype html><meta charset=utf-8>#{body}"]] unless type

      sleep query['sleep'].to_f if query['sleep']
      headers = {'content-type' => type}
      headers['x-frame-options'] = 'DENY' if query['deny']
      headers['content-disposition'] = 'attachment' if query['attachment']
      [(query['status'] || 200).to_i, headers, [content]]
    }, mode: :sim_embedded).tap {|s| s.visit '/' }
  }

  # What `tag` of the resource `url` comes to: the events it fires, whether it has a content navigable, its size, and
  # whether its fallback content is rendered.
  def shown(tag, url, attributes = '')
    session.evaluate_async_script(<<~JS, tag, url, attributes)
      const [tag, url, attributes, done] = arguments;
      document.body.innerHTML = `<${tag} ${attributes}><b>fb</b></${tag}>`;
      const el = document.body.firstChild, events = [];
      // (…the parser makes no child of an <embed>)
      el.onload = () => events.push('load');
      el.onerror = () => events.push('error');
      el[tag === 'object' ? 'data' : 'src'] = url;
      setTimeout(() => {
        const fallback = tag === 'object' && el.firstChild.offsetWidth > 0;
        done([events.join(), length, fallback ? 'fallback' : `${el.offsetWidth}x${el.offsetHeight}`]);
      }, 200);
    JS
  end

  it "shows a document in a content navigable, an image as an image, and an object's fallback for anything else" do
    expected = {
      '/html'               => ['load', 1, '300x150'],
      '/text'               => ['load', 1, '300x150'],
      '/xml'                => ['load', 1, '300x150'],
      '/svg'                => ['load', 1, '120x60'],
      '/pdf'                => ['load', 1, '300x150'],
      'about:blank'         => ['load', 1, '300x150'],
      'data:text/html,<p>x' => ['load', 1, '300x150'],
      '/png'                => ['load', 0, '100x100'],
      '/zip'                => ['error', 0, 'fallback'],
      '/bytes'              => ['error', 0, 'fallback'],
      '/html?status=404'    => ['error', 0, 'fallback'],
      '/png?status=500'     => ['error', 0, 'fallback'],
      '/html?deny=1'        => ['error', 0, 'fallback'],
      'javascript:"x"'      => ['error', 0, 'fallback'],
      'http://[bad'         => ['error', 0, 'fallback'],
      # (…HTML: "the user agent must … jump to the step below labeled fallback" with no event, as Firefox; Chrome fires `error`)
      '/broken'             => ['', 0, 'fallback'],
      ''                    => ['', 0, 'fallback']
    }
    expect(expected.keys.to_h {|url| [url, shown('object', url)] }).to eq(expected)
  end

  # (…its status ignored, HTML's embed setup steps have no step for it: Chrome; Firefox shows nothing of a 404's. A network
  # error's `load`, a refused frame's among them: HTML and Chrome, where Firefox fires nothing)
  it 'shows an embed\'s document or image, whatever its status, and nothing for anything else' do
    expected = {
      '/html'            => ['load', 1, '300x150'],
      '/svg'             => ['load', 1, '120x60'],
      '/png'             => ['load', 0, '100x100'],
      '/html?status=404' => ['load', 1, '300x150'],
      '/html?deny=1'     => ['load', 0, '300x150'],
      '/zip'             => ['', 0, '300x150'],
      'javascript:"x"'   => ['', 0, '300x150']
    }
    expect(expected.keys.to_h {|url| [url, shown('embed', url)] }).to eq(expected)
  end

  it 'takes the type its element names where the response names none to go by, and fetches none of a type it shows none of' do
    expect(shown('object', '/bytes', 'type="image/png"')).to eq(['load', 0, '100x100'])
    expect(shown('object', '/html', 'type="text/plain"')).to eq(['load', 1, '300x150'])
    requests.clear
    expect(shown('object', '/html', 'type="application/x-nope"')).to eq(['error', 0, 'fallback'])
    expect(shown('embed', '/html', 'type="application/x-nope"')).to eq(['', 0, '300x150'])
    expect(requests).to eq([])
  end

  # (…an attachment's and a 204's navigable at its initial about:blank, with no event: Chrome, and a download as a frame's
  # is; Firefox shows the fallback)
  it 'downloads an attachment, its navigable left at about:blank' do
    expect(shown('object', '/html?attachment=1')).to eq(['', 1, '300x150'])
    expect(session.evaluate_script('document.body.firstChild.contentDocument.URL')).to eq('about:blank')
  end

  context 'with one of each' do
    let(:body) { '<body><object id=o name=on data="/html"></object><embed id=e name=en src="/svg"><object id=i name=im data="/png"></object>' }

    it 'reaches the document as a frame\'s' do
      expect(session.evaluate_script(<<~JS)).to eq([2, true, true, true, 'on', true, true, 'kid', '/html', 'object', 'embed'])
        [length, o.contentWindow === window[0], window.on === window[0], window[0].frameElement === o, window[0].name,
         window[1].frameElement === e, window.en === window[1], o.contentDocument.title, window[0].location.pathname,
         performance.getEntriesByType('resource').find((x) => x.name.endsWith('/html')).initiatorType,
         performance.getEntriesByType('resource').find((x) => x.name.endsWith('/svg')).initiatorType]
      JS
      # (…HTML's `getSVGDocument()`: null for a document of no SVG type — Firefox gives any)
      expect(session.evaluate_script('[o.getSVGDocument(), e.getSVGDocument().documentElement.localName]')).to eq([nil, 'svg'])
      expect(session.evaluate_script('[i.contentWindow, i.contentDocument, window.im === i]')).to eq([nil, nil, true])
    end

    it 'takes within_frame into it' do
      session.within_frame(session.find('#o')) do
        session.fill_in 'i', with: 'typed'
        expect(session.find('#i').value).to eq('typed')
        session.click_link 'next'
        expect(session).to have_text('other')
      end
      # (…its attribute its own still, its navigable's history the page's)
      expect(session.evaluate_script("[o.getAttribute('data'), window[0].location.pathname, history.length]")).to eq(['/html', '/other', 2])
      session.go_back
      expect(poll_until { session.evaluate_script('window[0].location.pathname') == '/html' }).to be(true)
    end

    it 'paints its document, and its image' do
      pixels = Dir.mktmpdir {|dir|
        path = File.join(dir, 'shot.png')
        session.driver.save_screenshot(path)
        image = Raster.read(path)
        rects = session.evaluate_script("['o', 'e', 'i'].map((id) => { const r = document.getElementById(id).getBoundingClientRect(); return [r.right - 5, r.bottom - 5].map(Math.floor); })")
        rects.map {|x, y| image[x, y].first(3) }
      }
      square = Raster.read(File.expand_path('wpt/common/square.png', __dir__))
      expect(pixels).to eq([[0, 160, 0], [0, 160, 0], square[95, 95].first(3)])
    end

    it 'destroys the navigable as it is removed, or shows something else' do
      expect(session.evaluate_script('(() => { window.w = window[0]; o.remove(); return [w.closed, length]; })()')).to eq([true, 1])
      session.execute_script("window.w = window[0]; e.src = '/png'")
      expect(poll_until { session.evaluate_script('length === 0 && [w.closed, e.offsetWidth]') }).to eq([true, 100])
      session.execute_script("i.data = '/svg'")
      expect(poll_until { session.evaluate_script('length === 1 && i.offsetWidth') }).to eq(120)
      # (…and one that goes on to another document sized by it)
      session.execute_script("window[0].location = '/html'")
      expect(poll_until { session.evaluate_script("window[0].location.pathname === '/html' && window[0].document.title === 'kid' && i.offsetWidth") }).to eq(300)
    end

    it 'navigates the navigable it has as its attribute changes, its history entry replaced' do
      session.execute_script("window.w = window[0]; o.data = '/other'")
      expect(poll_until { session.evaluate_script("w.location.pathname === '/other' && [window[0] === w, history.length]") }).to eq([true, 1])
    end
  end

  # (…HTML: "if the element is not being rendered, then jump to the step below labeled fallback"; it loads once it is —
  # Chrome. Hidden since, it keeps what it shows: Chrome and Firefox)
  it 'loads nothing of one not rendered until it is' do
    session.execute_script(<<~JS)
      document.body.innerHTML = '<div id=d style="display:none"><object id=o data="/html"></object><embed id=e src="/svg"></div>';
      window.events = [];
      for (const el of [o, e]) el.onload = () => events.push(el.id);
    JS
    2.times { session.evaluate_async_script('setTimeout(arguments[0], 100)') }
    expect([requests, session.evaluate_script('[length, events.join()]')]).to eq([['/'], [0, '']])
    session.execute_script("d.style.display = ''")
    expect(poll_until { session.evaluate_script('events.length === 2 && [length, o.offsetWidth, e.offsetWidth]') }).to eq([2, 300, 120])
    session.execute_script("d.style.display = 'none'")
    session.evaluate_async_script('setTimeout(arguments[0], 100)')
    expect(session.evaluate_script('length')).to eq(2)
  end

  it 'shows what it asked for though it is hidden by the time that comes, asked for once' do
    session.execute_script(<<~JS)
      document.body.innerHTML = '<object id=o data="/html?sleep=0.3"></object>';
      window.events = [];
      o.onload = () => events.push('load');
      setTimeout(() => { o.style.display = 'none' }, 100);
    JS
    expect(poll_until { session.evaluate_script('events.length === 1 && [o.offsetWidth, length]') }).to eq([0, 1])
    session.evaluate_async_script("o.style.display = ''; setTimeout(arguments[0], 100)")
    expect([requests.count('/html'), session.evaluate_script('events.length')]).to eq([1, 1])
  end

  # (…HTML has a rule for an `<iframe>` alone; Chrome and Firefox let a document hold itself once, whatever its element,
  # and Firefox shows the next one's fallback content, as here, where Chrome leaves an about:blank document)
  context 'in the document it names' do
    let(:body) { %(<body>#{%w[object embed].map {|tag| %(<#{tag} #{tag == 'object' ? 'data' : 'src'}="/nested/#{tag}"></#{tag}>) }.join}) }

    it 'nests it once, however many there are' do
      %w[object embed].each do |tag|
        attribute = tag == 'object' ? 'data' : 'src'
        resources["/nested/#{tag}"] = ['text/html', "<!doctype html>#{%(<#{tag} #{attribute}="/nested/#{tag}#x"><b>fb</b></#{tag}>) * 2}"]
      end
      session.visit '/'
      depth = 'const depth = (w) => w.length ? 1 + Math.max(...Array.from({length: w.length}, (_, i) => depth(w[i]))) : 0;'
      expect(poll_until { session.evaluate_script("(() => { #{depth} return depth(window) === 2 && [window[0], window[1]].map((w) => [w.length, w[0].length, w[0].document.querySelector('b').offsetWidth > 0]) })()") }).to eq([[2, 0, true], [2, 0, true]])
    end
  end

  # HTML navigates the navigable to a response that makes a document, which asks the one it has first, and destroys it for
  # any other (Chrome and Firefox unload it then too).
  it 'asks its document whether it may be unloaded for another document alone' do
    session.evaluate_async_script(<<~JS)
      document.body.innerHTML = '<object id=o data="/html"></object>';
      window.events = [];
      window.watch = () => ['beforeunload', 'pagehide', 'unload'].forEach((t) => window[0].addEventListener(t, () => events.push(t)));
      o.addEventListener('load', () => { events.push('load'); arguments[0](); }, {once: true});
    JS
    expect(session.evaluate_async_script("watch(); events.length = 0; o.onload = () => arguments[0](events.join()); o.data = '/other'")).to eq('beforeunload,pagehide,unload')
    expect(session.evaluate_async_script("watch(); events.length = 0; o.onload = () => arguments[0](events.join()); o.data = '/png'")).to eq('')
  end

  it 'keeps its document, with no event, where the user declines to leave it' do
    resources['/sized'] = resources['/svg']
    session.evaluate_async_script(%q(document.body.innerHTML = '<object id=o data="/sized"></object>'; o.onload = () => arguments[0]()))
    session.within_frame(session.find('#o')) do
      session.find('rect').click
      session.execute_script("addEventListener('beforeunload', (e) => e.preventDefault())")
    end
    session.execute_script("window.events = []; o.onload = () => events.push('load')")
    session.dismiss_confirm { session.evaluate_async_script("o.data = '/other'; setTimeout(arguments[0], 100)") }
    expect(session.evaluate_script('[events.length, window[0].location.pathname, o.offsetWidth]')).to eq([0, '/sized', 120])
  end

  it "shows an object's nested one as its fallback content, processed as it is shown and no more as it is not" do
    session.execute_script("document.body.innerHTML = '<object id=o data=\"/zip\"><object id=n data=\"/html\"></object></object>'")
    expect(poll_until { session.evaluate_script('length === 1 && n.contentDocument !== null && n.offsetWidth') }).to eq(300)
    session.execute_script("o.data = '/svg'")
    expect(poll_until { session.evaluate_script('o.contentDocument !== null && [length, n.contentDocument, o.offsetWidth]') }).to eq([1, nil, 120])
  end

  context "in a sandboxed frame's document" do
    let(:body) { '<body><iframe id=f sandbox="allow-same-origin allow-scripts" src="/holder"></iframe>' }

    it 'has its sandboxing flags' do
      resources['/holder'] = ['text/html', '<!doctype html><object id=o data="/scripted"></object>']
      resources['/scripted'] = ['text/html', '<!doctype html><script>try { parent.r = String(window.open("/other")) } catch (e) { parent.r = e.name }</script>']
      expect(poll_until { session.evaluate_script('f.contentWindow.r') }).to eq('null')
    end
  end

  # A plugin of no URL is one of its `type` alone, which `object-src 'none'` — an empty list — blocks, and no other list
  # (CSP §6.1.11).
  context 'under an object-src' do
    let(:page_headers) { {'content-security-policy' => "object-src #{source}"} }
    let(:body) { '<script>window.v = []; document.addEventListener("securitypolicyviolation", (e) => v.push(e.effectiveDirective + " " + e.blockedURI))</script><body>' }

    def violations(html)
      session.evaluate_async_script('document.body.innerHTML = arguments[0]; setTimeout(arguments[1], 100)', html)
      session.evaluate_script('v').map {|x| x.sub('http://www.example.com', '') }
    end

    context "of 'none'" do
      let(:source) { "'none'" }

      # (…one of a type no fetch is made for too: Chrome, WPT object-in-svg-foreignobject)
      it 'blocks a document, a plugin of no URL and one of a type nothing shows' do
        expect(violations('<object type="application/x-nope"></object>').length).to eq(1)
        expect(violations('<embed type="application/x-nope" src="/zip">').last).to eq('object-src /zip')
        expect(violations('<object data="/html"></object>').last).to eq('object-src /html')
        # (…none of one in a document of no window)
        count = session.evaluate_script('v.length')
        session.evaluate_async_script(<<~JS)
          const doc = new DOMParser().parseFromString('<object></object><embed>', 'text/html');
          doc.querySelectorAll('object, embed').forEach((e) => { e.type = 'x/y' });
          setTimeout(arguments[0], 50);
        JS
        expect(session.evaluate_script('v.length')).to eq(count)
        expect(session.evaluate_script('length')).to eq(0)
      end
    end

    context "of 'self'" do
      let(:source) { "'self'" }

      it 'allows both, and blocks another origin\'s' do
        expect(violations('<object type="application/x-nope"></object><object data="/html"></object>')).to eq([])
        expect(session.evaluate_script('length')).to eq(1)
        expect(violations('<embed src="http://other.example.com/html">')).to eq(['object-src http://other.example.com'])
      end
    end
  end

  # A frame is a caret's one step, and so a deletion's (Chrome and Firefox; WPT editing/run/forwarddelete).
  it 'is deleted whole, with no character past it' do
    ['<object data="/html">def</object>', '<embed src="/html">', '<iframe src="/html"></iframe>'].each do |frame|
      after = session.evaluate_script(<<~JS, frame)
        (() => {
          document.body.innerHTML = `<div contenteditable>abc${arguments[0]}ghi</div>`;
          const host = document.body.firstChild;
          getSelection().collapse(host.firstChild, 3);
          document.execCommand('forwarddelete');
          return host.innerHTML;
        })()
      JS
      expect(after).to eq('abcghi'), frame
    end
  end

  # (…a media element's fallback content is no step of its own, nor is a frame of no box: Chrome and Firefox)
  it 'is left where it has no box, as a media element alone in its host is' do
    ['<iframe style="display: contents"></iframe>', '<video>fb</video>', '<audio controls></audio>'].each do |content|
      kept = session.evaluate_script(<<~JS, content)
        (() => {
          document.body.innerHTML = `<div contenteditable>${arguments[0]}</div>`;
          const host = document.body.firstChild;
          getSelection().collapse(host, 0);
          document.execCommand('forwarddelete');
          return host.children.length === 1 && host.firstChild.localName !== 'br';
        })()
      JS
      expect(kept).to be(true), content
    end
  end

  # HTML §4.8.6 "potentially active": it "has either a src attribute set or a type attribute set". (…an `<embed>` of neither
  # has no box in Chrome; Firefox lays it out all the same)
  it 'is laid out where it names a type alone, and not where it names nothing' do
    session.execute_script "document.body.innerHTML = '<embed style=\"width: 30px; height: 20px\">';"
    size = -> { session.evaluate_script('(() => { const r = document.querySelector("embed").getBoundingClientRect(); return [r.width, r.height]; })()') }
    expect(size.call).to eq([0, 0])
    session.execute_script "document.querySelector('embed').setAttribute('type', 'application/x-none');"
    expect(size.call).to eq([30, 20])
    session.execute_script "document.querySelector('embed').removeAttribute('type');"
    expect(size.call).to eq([0, 0])
  end
end
