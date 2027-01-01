# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# HTML's shared declarative refresh steps: a `<meta http-equiv=refresh>` inserted into the document's tree, or a
# `Refresh` response header, navigates the document to its URL — its own where it names none — once its delay is up
# after the document has loaded, replacing its session history entry; none for a `javascript:` URL, and none for one in a
# shadow tree. Of two the one due first, the later of two due together (Chrome 159, Firefox 162), where HTML has the first
# one alone: "If document's will declaratively refresh is true, then return."
RSpec.describe 'a declarative refresh' do
  include PollUntil

  let(:seen) { Hash.new(0) }
  let(:session) do
    simulated_session(lambda {|env|
      seen[env['PATH_INFO']] += 1
      html = ->(body, headers = {}) { [200, {'content-type' => 'text/html'}.merge(headers), ["<!DOCTYPE html><meta charset=utf-8>#{body}"]] }
      case env['PATH_INFO']
      when '/meta' then html.(%(<title>meta</title><meta http-equiv=Refresh content="0; URL='/second'"><meta http-equiv=refresh content="0; url='/landed?from=meta'"><meta http-equiv=refresh content="1; url=/third">))
      when '/header' then html.('<title>header</title>', {'refresh' => '0;url=/landed?from=header'})
      when '/js' then html.(%(<title>js</title><meta http-equiv=refresh content="0; url=javascript:document.title='ran'">))
      when '/shadow' then html.('<title>shadow</title><div id=h></div><script>h.attachShadow({mode: "open"}).innerHTML = \'<meta http-equiv=refresh content="0; url=/landed">\'</script>')
      when '/base' then html.(seen['/base'] > 2 ? '<title>base</title>' : '<title>base</title><base href="/other/"><meta http-equiv=refresh content="0">')
      when '/both' then html.('<title>both</title><meta http-equiv=refresh content="0; url=/landed?from=meta">', {'refresh' => '0;url=/landed?from=header'})
      when '/utf8' then html.('<title>utf8</title>', {'refresh' => '0;url=/landed?from=café'})
      when '/landed' then html.("<title>landed #{env['QUERY_STRING']}</title>")
      when '/framed' then html.('<title>framed</title><script>window.L = []; onload = () => L.push("load")</script><iframe src="/r1"></iframe>')
      when '/r1' then html.('<meta http-equiv=refresh content="0;url=/r2"><script>onload = () => top.L.push("r1-load")</script><img src="/slow.png">')
      when '/slow.png'
        sleep 0.1
        [404, {}, ['']]
      when '/r2' then html.('<script>top.L.push("refreshed")</script>')
      else html.('')
      end
    })
  end

  # (…a header the app gave as UTF-8 text read as that text, as it always was here — not isomorphic-decoded)
  it 'reads a Refresh header given as UTF-8 text as that text' do
    session.visit '/utf8'
    expect(poll_until { session.title.start_with?('landed') && session.title }).to eq('landed from=caf%C3%A9')
  end

  # (…its navigation begun after the tasks its document's load queued: the parent's `load`, which a frame's navigation begun
  # first would delay again — Chrome and Firefox, rv-end-probe `a15_refresh0`)
  it "refreshes a frame after its parent's load" do
    session.visit '/framed'
    expect(poll_until { session.evaluate_script('L.length >= 3 && L.join(" ")') }).to eq('r1-load load refreshed')
  end

  it 'navigates to the last of those due first, its entry replaced' do
    session.visit '/'
    session.visit '/meta'
    expect(poll_until { session.title == 'landed from=meta' && session.title }).to eq('landed from=meta')
    session.go_back
    expect(session.current_path).to eq('/')
    session.visit '/header'
    expect(poll_until { session.title == 'landed from=header' && session.title }).to eq('landed from=header')
  end

  it "takes no javascript: URL's" do
    session.visit '/js'
    session.evaluate_script('1')
    expect([session.current_path, session.title]).to eq(['/js', 'js'])
  end

  it 'takes none in a shadow tree' do
    session.visit '/shadow'
    session.evaluate_script('1')
    expect([session.current_path, session.title]).to eq(['/shadow', 'shadow'])
  end

  # (…none named the document's URL, not its base URL — one with a fragment kept, its navigation a fragment one — and a
  # `<meta>` the later, after the header its document came with)
  it "takes the document's own URL where none is named, and a meta's over a header's" do
    session.visit '/base'
    expect(poll_until { seen['/base'].to_i >= 2 && seen['/base'] }).to be >= 2
    expect(seen.key?('/other/')).to be(false)
    session.visit '/both'
    expect(poll_until { session.title.start_with?('landed') && session.title }).to eq('landed from=meta')
  end

  # Each `[what becomes of it, the document a second and a half later]`: a refresh in a frame, of `/a` in a second. (Chrome 159
  # and Firefox 162 but for `document.open()` alone, after which Chrome's never comes; HTML has nothing let go of it.)
  {
    'stop() in its document'                           => ['w.stop()', ''],
    'stop() in the document round it'                  => ['stop()', ''],
    'one after stop()'                                 => ['w.stop(); more(0)', '/b'],
    'a later one, due sooner'                          => ['more(0)', '/b'],
    'a later one, due as it is'                        => ['more(1)', '/b'],
    'a later one, due after it'                        => ['more(2)', '/a'],
    'a navigation of its document'                     => ['w.location = "/c"', '/c'],
    'a form its document submits'                      => ["w.document.body.innerHTML = '<form action=/c></form>'; w.document.forms[0].submit()", '/c'],
    "a navigation to a fragment of its document's"     => ['w.location.hash = "x"', '/a'],
    'document.open()'                                  => ['w.document.open(); w.document.close()', '/a'],
    'one written into the document opened, due sooner' => [%(w.document.open(); w.document.write('<meta http-equiv=refresh content="0;url=/b">'); w.document.close()), '/b']
  }.each do |what, (script, path)|
    it "meets #{what}" do
      session.visit '/'
      got = session.evaluate_async_script(<<~JS)
        const done = arguments[0], frame = document.createElement('iframe');
        frame.srcdoc = '<meta http-equiv=refresh content="1;url=/a">';
        frame.onload = () => {
          const w = frame.contentWindow;
          const more = (seconds) => {
            const meta = w.document.createElement('meta');
            meta.httpEquiv = 'refresh';
            meta.content = seconds + ';url=/b';
            w.document.head.append(meta);
          };
          let path = '';
          frame.onload = () => { if (w.location.protocol !== 'about:') path = w.location.pathname; };
          #{script};
          setTimeout(() => done(path), 1500);
        };
        document.body.append(frame);
      JS
      expect(got).to eq(path)
    end
  end

  # (…whatwg/html#4003: a document that refreshes with no delay is as one navigated already; Chrome 159 and Firefox 162)
  it "has document.open() abort the requests of a document that refreshes at once" do
    session.visit '/'
    asked = ->(seconds) {
      session.evaluate_async_script(<<~JS)
        const done = arguments[0], frame = document.createElement('iframe');
        frame.srcdoc = '<meta http-equiv=refresh content="#{seconds};url=/a">';
        frame.onload = () => {
          frame.onload = null;
          frame.contentWindow.fetch('/b').then(() => done('fetched'), (e) => done(e.name));
          frame.contentDocument.open();
        };
        document.body.append(frame);
      JS
    }
    expect([asked.(0), asked.(1)]).to eq(['TypeError', 'fetched'])
  end
end
