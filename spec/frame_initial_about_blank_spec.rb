# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# A frame's `src` is a navigation, and HTML navigates in parallel with the document that inserted the frame: until its
# response is in, the frame's document is the initial about:blank one its navigable was created with ("create a new
# child navigable"), which a read of `contentWindow` / `contentDocument` meanwhile answers — and the navigation's
# document then replaces it, its load a task of the frame's own ("the end"), the container's `load` after it. A frame
# with no `src` (or one matching about:blank) loads its about:blank document synchronously on insertion ("process the
# iframe attributes"), so a script writing into it right after finds it there.
RSpec.describe "a frame's initial about:blank document" do
  include PollUntil

  html = ->(body) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{body}"]] }

  # Chrome 156 and Firefox 159, measured 2026-11-01: "about:blank complete about:blank", then the child's script, its
  # load, the container's load at its own URL and the same WindowProxy, then the page's load — the initial about:blank's
  # Window kept for the document of its origin (HTML "create and initialize a Document object"): what the parent set on it
  # the child's own, its load listener run.
  it "answers a read of a src frame's window during the parse with its initial about:blank, then loads the src" do
    app = lambda {|env|
      next html.("<body><script>parent.log.push('child script ' + window.foo)</script><script>addEventListener('load', () => parent.log.push('child load'))</script>") if env['PATH_INFO'] == '/child'

      html.(<<~HTML)
        <body><script>var log = [];</script><iframe id="f" src="/child"></iframe>
        <script>
          var w = f.contentWindow;
          log.push([w.location.href, w.document.readyState, f.contentDocument.URL].join(' '));
          w.foo = 1;
          w.addEventListener('load', () => log.push('initial window listener'));
          f.addEventListener('load', () => log.push('container load ' + f.contentWindow.location.pathname + ' ' + (f.contentWindow === w)));
          addEventListener('load', () => log.push('top load'));
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    poll_until { session.evaluate_script('log.length') >= 6 }
    expect(session.evaluate_script('log')).to eq(
      [
        'about:blank complete about:blank',
        'child script 1',
        'initial window listener',
        'child load',
        'container load /child true',
        'top load'
      ]
    )
  end

  # Chrome and Firefox: a srcdoc frame and a src one inserted by script are about:blank right after the insertion; one
  # with no src is about:blank too, its body there to write into.
  it 'is what a frame inserted by script has until its navigation completes' do
    app = lambda {|env|
      next html.('<body>child') if env['PATH_INFO'] == '/child'

      html.(<<~HTML)
        <body><script>
          var log = [];
          var g = document.createElement('iframe'); g.src = '/child'; document.body.append(g);
          log.push('src ' + g.contentWindow.location.href + ' ' + g.contentDocument.readyState);
          var h = document.createElement('iframe'); h.srcdoc = '<p>x'; document.body.append(h);
          log.push('srcdoc ' + h.contentWindow.location.href + ' ' + h.contentDocument.body.innerHTML);
          var k = document.createElement('iframe'); document.body.append(k);
          k.contentDocument.body.innerHTML = 'written';
          log.push('blank ' + k.contentWindow.location.href + ' ' + k.contentDocument.body.textContent);
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    expect(session.evaluate_script('log')).to eq(['src about:blank complete', 'srcdoc about:blank ', 'blank about:blank written'])
    poll_until { session.evaluate_script('g.contentDocument.body.textContent') == 'child' }
    expect(session.evaluate_script('h.contentDocument.body.innerHTML')).to eq('<p>x</p>')
  end

  # The driver waits for the page's load, which waits for its frames' documents: `within_frame` right after `visit`
  # finds the src document's content, never the initial about:blank.
  it 'is never what within_frame finds after visit' do
    app = lambda {|env|
      next html.('<body><p id="inner">framed</p>') if env['PATH_INFO'] == '/child'

      html.('<body><iframe id="f" src="/child"></iframe><script>f.contentWindow;</script>')
    }
    session = simulated_session(app)
    session.visit '/'
    session.within_frame('f') do
      expect(session.find(:css, '#inner').text).to eq('framed')
    end
  end

  # A javascript: URL navigating the frame is evaluated in its initial about:blank (HTML "evaluate a javascript: URL"),
  # which stays where the result is no string: what the parent wrote into it, and set on its window, kept — the editor's
  # `javascript:void 0` frame. Chrome 156, measured 2026-11-01.
  it 'keeps a javascript: URL frame at the document its parent wrote into' do
    app = lambda {|_env|
      html.(<<~HTML)
        <body><script>var log = [];</script>
        <iframe id="f" src="javascript:void(parent.log.push('js ran foo=' + window.foo))"></iframe>
        <script>
          var w = f.contentWindow, d = f.contentDocument; w.foo = 'x'; d.body.innerHTML = 'kept';
          f.onload = () => log.push('cload body=' + f.contentDocument.body.textContent + ' foo=' + f.contentWindow.foo + ' sameDoc=' + (d === f.contentDocument));
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    poll_until { session.evaluate_script('log.length') >= 2 }
    expect(session.evaluate_script('log')).to eq(['js ran foo=x', 'cload body=kept foo=x sameDoc=true'])
  end

  # `document.open()` of the initial about:blank stops the navigation its `src` began (HTML "document open steps" → "stop
  # loading"): one container load, the written document's, which takes the URL of the document whose script opened it.
  # Chrome 156 (which fires that load inside `close()`, Firefox after it) and Firefox 159 alike.
  it 'is opened in place of the navigation, which document.open() stops' do
    app = lambda {|env|
      next html.('<body>child') if env['PATH_INFO'] == '/child'

      html.(<<~HTML)
        <body><script>
          var log = [], f = document.createElement('iframe'); f.src = '/child'; document.body.append(f);
          f.addEventListener('load', () => log.push('cload ' + f.contentDocument.URL + ' ' + f.contentDocument.body.textContent));
          var d = f.contentDocument; d.open(); d.write('<body>written'); d.close();
          log.push('url ' + d.URL);
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    poll_until { session.evaluate_script('log.length') >= 2 }
    sleep 0.1
    expect(session.evaluate_script('log')).to eq(['url http://www.example.com/', 'cload http://www.example.com/ written'])
  end

  # Another navigation of the frame's navigable replaces the one its `src` began (HTML "navigate": one ongoing navigation)
  # — its location's set on the initial about:blank, a link targeting it by name, `window.open` naming it: only the
  # second document loads, its container's load fired once. Chrome 156 (WPT-style probes a7, a7b, a7c of the review).
  {
    'its location set on the initial about:blank' => "f.contentWindow.location.href = '/second';",
    'a link targeting it by name'                 => 'l.click();',
    '`window.open` naming it'                     => "open('/second', 'n');"
  }.each do |how, navigate|
    it "gives way to a later navigation of the frame: #{how}" do
      app = lambda {|env|
        next html.("<body><script>parent.log.push('script ' + location.pathname)</script>") unless env['PATH_INFO'] == '/'

        html.(<<~HTML)
          <body><script>var log = [];</script><iframe id="f" name="n" src="/first"></iframe><a id="l" href="/second" target="n">x</a>
          <script>
            f.addEventListener('load', () => log.push('cload ' + f.contentWindow.location.pathname));
            #{navigate}
          </script>
        HTML
      }
      session = simulated_session(app)
      session.visit '/'
      poll_until { session.evaluate_script('log.length') >= 2 }
      sleep 0.1
      expect(session.evaluate_script('log')).to eq(['script /second', 'cload /second'])
    end
  end

  # …the initial about:blank's Window kept for that navigation's document as it would be for the `src`'s own: Chrome 159 and
  # Firefox 162. (…where the frame had no `src`, its about:blank loaded, both make another.)
  {
    'its location set'             => "w.location = '/second'",
    '`location.replace()`'         => "w.location.replace('/second')",
    '`open()` of the frame itself' => "w.open('/second', '_self')",
    'its location set in a timer'  => "setTimeout(() => { w.location = '/second' }, 20)"
  }.each do |how, navigate|
    it "keeps its Window for a navigation that overtook its src's: #{how}" do
      app = lambda {|env|
        if env['PATH_INFO'] == '/first'
          sleep 0.2
          next html.('<body>first')
        end
        next html.('<body><script>parent.log.push(`${location.pathname} ${window.foo}`)</script>') if env['PATH_INFO'] == '/second'

        html.(<<~HTML)
          <body><script>
            var log = [];
            addEventListener('load', () => {
              const f = document.createElement('iframe'); f.src = '/first'; document.body.append(f);
              const w = f.contentWindow; w.foo = 1;
              w.addEventListener('load', () => log.push('listener'));
              f.onload = () => log.push('container ' + f.contentWindow.foo);
              #{navigate};
            });
          </script>
        HTML
      }
      session = simulated_session(app)
      session.visit '/'
      expect(session.evaluate_async_script('setTimeout(() => arguments[0](log), 600)')).to eq(['/second 1', 'listener', 'container 1'])
    end
  end

  # …and a reload of it no navigation: the `src`'s goes on (Chrome 159 and Firefox 162).
  it 'is not reloaded over the navigation of its src' do
    app = lambda {|env|
      next html.('<body>child') if env['PATH_INFO'] == '/child'

      html.(<<~HTML)
        <body><script>
          var log = [], f = document.createElement('iframe'); f.src = '/child'; document.body.append(f);
          f.onload = () => log.push(f.contentWindow.location.pathname);
          f.contentWindow.location.reload();
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    expect(session.evaluate_async_script('setTimeout(() => arguments[0](log), 100)')).to eq(['/child'])
  end

  # A frame of another origin, an app's embed, which is not built as it connects: read while its navigation is under way,
  # it is the initial about:blank, of the parent's origin, and the embed's document after. Chrome 156.
  it "is an embed's of another origin until its document is in" do
    app = lambda {|env|
      next html.('<body>embed') if env['HTTP_HOST'] == 'other.example'

      html.(<<~HTML)
        <body><script>var log = [];</script><iframe id="f" src="http://other.example/embed"></iframe>
        <script>
          var w = f.contentWindow;
          log.push(w.location.href + ' ' + !!f.contentDocument);
          f.onload = () => log.push('cload ' + (f.contentWindow === w) + ' ' + f.contentDocument);
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    poll_until { session.evaluate_script('log.length') >= 2 }
    expect(session.evaluate_script('log')).to eq(['about:blank true', 'cload true null'])
  end

  # The Window that is kept keeps its History and its CustomElementRegistry: HTML has each be the Document's ("return this's
  # associated Document's history object"), another's with the document that takes the initial about:blank's place, and
  # Chrome 159 and Firefox 162 both keep the two (measured 2026-12-30).
  it 'leaves its history and its custom element registry to the document of its origin after it' do
    app = lambda {|env|
      next html.('<body>child') if env['PATH_INFO'] == '/child'

      html.(<<~HTML)
        <body><iframe id="f" src="/child"></iframe>
        <script>
          var w = f.contentWindow, kept = [w.history, w.customElements], seen;
          f.onload = () => { seen = [w.location.pathname, w.history === kept[0], w.customElements === kept[1]]; };
        </script>
      HTML
    }
    session = simulated_session(app)
    session.visit '/'
    expect(poll_until { session.evaluate_script('seen') }).to eq(['/child', true, true])
  end
end
