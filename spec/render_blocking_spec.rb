# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# HTML's render-blocking mechanism (§3.1.6): a page is not rendered — no animation frame callback of it runs — while its parser
# has yet to come to the body, nor while an element that blocks rendering is under way. Chrome 159 and Firefox 162 alike
# (2026-12-29), but where an example says otherwise.
RSpec.describe 'render blocking' do
  include PollUntil

  # The page of `markup`, what it logs once `count` things are: `frame` the first animation frame callback, asked for in the
  # head; a `/slow…` resource is 200 ms coming, a `/slower…` one 500, a script logging `ran`.
  def log_of(markup, count: 3)
    app = lambda {|env|
      path = env['PATH_INFO']
      sleep(path.start_with?('/slower') ? 0.5 : 0.2) if path.start_with?('/slow')
      type, body =
        case path
        when '/'      then ['text/html', "<!DOCTYPE html><meta charset=utf-8><script>window.log = []; requestAnimationFrame(() => log.push('frame')); onload = () => log.push('load')</script>#{markup}"]
        when /\.js$/  then ['text/javascript', "log.push('ran')"]
        when /\.css$/ then ['text/css', 'body { color: rgb(1, 2, 3) }']
        else return [404, {'content-type' => 'text/plain'}, ['']]
        end
      [200, {'content-type' => type, 'cache-control' => 'no-store'}, [body]]
    }
    session = simulated_session(app)
    session.visit '/'
    poll_until { session.evaluate_script('log.length') >= count }
    session.evaluate_script('log')
  end

  it 'renders a page ahead of an async script, and after one that asks to block it' do
    expect(log_of('<script async src="/slow.js"></script><body>text')).to                 eq(%w[frame ran load])
    expect(log_of('<script async blocking="render" src="/slow.js"></script><body>text')).to eq(%w[ran frame load]).or eq(%w[ran load frame])
  end

  it "renders a page after its head's style sheet" do
    sheet = '<link rel="stylesheet" href="/slow.css" onload="log.push(\'sheet\')">'

    expect(log_of("#{sheet}<body>text")).to                                   start_with('sheet')
    # (…one that styles nothing now, and one in the body, block nothing)
    expect(log_of("#{sheet.sub('rel', 'media="print" rel')}<body>text")).to   start_with('frame')
    expect(log_of("<body>text<script>document.body.append(document.createRange().createContextualFragment(`#{sheet}`))</script>")).to start_with('frame')
  end

  describe "of a head's style sheet that is loaded again" do
    # What is logged of a page whose head's sheet is loaded again by a script `ahead` of it, or `after` it, or in the `body` —
    # which the sheet blocks, as any after it — or as it is loaded (`onload`).
    def relogged(ahead: '', after: '1', body: '1', onload: '', count: 4)
      log_of(<<~HTML, count: count)
        <script>#{ahead}</script>
        <link id="k" rel="stylesheet" href="/slow.css" onload="log.push('sheet'); #{onload}">
        <script>#{after}</script>
        <body>text<script>#{body}</script>
      HTML
    end

    it 'is rendered ahead of what it loads once its body is there' do
      again  = "k.href = '/slower.css'"
      onload = "if (!this.again) { this.again = true; this.href = '/slower.css'; }"
      log    = %w[sheet frame sheet load]

      expect(relogged(body: again)).to                                                            eq(log)
      expect(relogged(body: "addEventListener('DOMContentLoaded', () => { #{again}; })")).to      eq(log)
      expect(relogged(body: "k.setAttribute('href', '/slower.css'); document.head.append(k)")).to eq(log)
      expect(relogged(onload: onload, after: '', body: '')).to                                    eq(log)
    end

    # HTML's "linked resource fetch setup steps" have "block rendering on element" for each fetch, which the document allows while
    # "the body element of document is null". (…Firefox 162; Chrome 159 renders it as its body comes)
    it 'is rendered after what it loads ahead of the body' do
      expect(relogged(after: "k.href = '/slower.css'").index('frame')).to be > 1
    end

    # …whatever it had to load as the parser put it in: it is "implicitly potentially render-blocking" by "created by its node
    # document's parser" alone. (…a `<style>` in Chrome 159 too; and a `media` that comes to match is no time to fetch it again, so
    # none to hold the page: Chrome's, Firefox 162 holds)
    it 'is rendered after the first sheet a script gives it ahead of the body' do
      sheet = ->(owner, script) { log_of("#{owner}<script>#{script}</script><body>text") }
      told  = %(onload="log.push('sheet')")

      # (…its first `load` that of a sheet of nothing)
      expect(sheet.call(%(<style id="k" #{told}></style>), "k.textContent = '@import url(/slow.css);'")).to              start_with('sheet', 'sheet')
      expect(sheet.call(%(<link id="k" rel="stylesheet" disabled href="/slow.css" #{told}>), 'k.disabled = false')).to   start_with('sheet')
      expect(sheet.call(%(<link id="k" rel="stylesheet" #{told}>), "k.href = '/slow.css'")).to                           start_with('sheet')
      expect(sheet.call(%(<link id="k" rel="stylesheet" media="print" href="/slow.css" #{told}>), "k.media = 'all'")).to start_with('frame')
    end

    # HTML's steps for the first, "it has become appropriate to fetch it again", return ahead of "unblock rendering": the element
    # is in the set until the second is in. (…Firefox 162; Chrome 159 lets go of it)
    it 'is rendered after what it loads as the first is under way' do
      expect(relogged(ahead: "setTimeout(() => { k.href = '/slower.css'; }, 50)", after: '', body: '', count: 3).first).to eq('sheet')
    end

    # "Whenever a render-blocking element becomes browsing-context disconnected, unblock rendering" (…Chrome 159; Firefox 162 holds)
    it 'is rendered as the sheet is taken out, though it is put back' do
      expect(relogged(ahead: 'setTimeout(() => { const link = k; link.remove(); document.head.append(link); }, 50)', after: '', body: '', count: 3).first).to eq('frame')
    end
  end

  # (…Chrome 159 and Firefox 162, where HTML's document "allows adding render-blocking elements" only while it has no body)
  it "holds a page whose script made its body to what its parser puts in the head after" do
    body = "<script>document.documentElement.append(document.createElement('body'))</script>"

    expect(log_of(%(#{body}<link rel="stylesheet" href="/slow.css" onload="log.push('sheet')"><body>text))).to                              start_with('sheet')
    expect(log_of(%(#{body}<link rel="expect" href="#z" blocking="render"><body>text<script src="/slow.js"></script><p id="z">end</p>))).to start_with('ran')
    expect(log_of(%(#{body}<script src="/slow.js"></script><body>text))).to                                                                 start_with('ran')
  end

  # (…the observer's callback run at the script's end tag, ahead of its preparation: WPT remove-attr-script-keeps-blocking.html)
  it "holds a page whose mutation observer made its body to the script whose end tag it ran at" do
    observer = <<~JS
      new MutationObserver(() => { if (document.getElementById('z') && !document.body) document.body = document.createElement('body') })
        .observe(document, {childList: true, subtree: true})
    JS

    expect(log_of(%(<script>#{observer}</script><script id="z" src="/slow.js"></script><body>text))).to start_with('ran')
  end

  # HTML: a document "allows adding render-blocking elements", and is so render-blocked, while "the body element of document is
  # null". (…Firefox 162; Chrome 159 renders one a script opened, body or none)
  it 'renders a document a script opened once it has a body, or is closed' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><body><iframe id="f"></iframe>']] })
    log     = lambda {|steps|
      session.visit '/'
      session.evaluate_async_script(<<~JS)
        const done = arguments[0], log = [], w = f.contentWindow, d = w.document;
        d.open();
        d.write('<title>x</title>');
        w.requestAnimationFrame(() => log.push('frame'));
        setTimeout(() => { log.push('then'); #{steps}; }, 100);
        setTimeout(() => done(log), 300);
      JS
    }

    expect(log.call('d.close()')).to              eq(%w[then frame])
    expect(log.call("d.write('<p>text')")).to     eq(%w[then frame])
    expect(log.call("d.write('<meta name=a>')")).to eq(%w[then])
  end

  it "renders a page ahead of a sheet its body has, in a shadow tree too" do
    expect(log_of('<body>text<link rel="stylesheet" href="/slow.css"><p>more', count: 2)).to                                                     start_with('frame')
    expect(log_of('<body><div><template shadowrootmode="open"><link rel="stylesheet" href="/slow.css"><p>text</template></div>', count: 2)).to start_with('frame')
  end

  # (…Chrome's, as "allows adding render-blocking elements" has it: "document's content type is "text/html""; Firefox holds it)
  it 'renders an XHTML page ahead of its sheet' do
    page = %(<html xmlns="http://www.w3.org/1999/xhtml"><head><script>window.log = []; requestAnimationFrame(() => log.push('frame'))</script><link rel="stylesheet" href="/slow.css" onload="log.push('sheet')"/></head><body>text</body></html>)
    session = simulated_session(lambda {|env|
      next [200, {'content-type' => 'application/xhtml+xml'}, [page]] if env['PATH_INFO'] == '/'

      sleep 0.2
      [200, {'content-type' => 'text/css'}, ['body { color: red }']]
    })
    session.visit '/'
    expect(poll_until { session.evaluate_script('log.length') == 2 && session.evaluate_script('log') }).to eq(%w[frame sheet])
  end

  it 'renders a page after a sheet or a script that a script put in its head to block it' do
    insert = lambda {|blocking|
      <<~HTML
        <script>
          const link = document.createElement('link');
          Object.assign(link, {rel: 'stylesheet', href: '/slow.css', blocking: '#{blocking}', onload: () => log.push('sheet')});
          document.head.append(link);
        </script>
        <body>text
      HTML
    }

    expect(log_of(insert.call('render'))).to start_with('sheet')
    expect(log_of(insert.call(''))).to       start_with('frame')
  end

  # (HTML says nothing of an attribute taken away; Chrome lets go, as WPT's remove-attr-unblocks-rendering.optional.html asks,
  # Firefox holds on)
  it 'lets go of an element that blocks rendering no more' do
    script = '<script id="s" async blocking="render" src="/slow.js"></script><body>text'

    expect(log_of("#{script}<script>s.blocking = ''</script>")).to eq(%w[frame ran load])
    # (…one out of the document: the text, and Chrome; Firefox holds on)
    expect(log_of("#{script}<script>s.remove()</script>")).to      start_with('frame')
  end

  it 'holds a page to the script its parser waits on in the head, taken out or put in the body meanwhile' do
    ['remove()', 'parentNode.nextSibling.append(s)'].each do |move|
      body = "document.documentElement.append(document.createElement('body'))"
      expect(log_of(%(<script>#{body}; setTimeout(() => s.#{move}, 50)</script><script id="s" src="/slow.js"></script>))).to start_with('ran')
    end
  end

  it 'holds a page whose script made its body to the script its parser waits on in the head' do
    expect(log_of("<script>setTimeout(() => { document.body = document.createElement('body'); }, 50)</script><script src=\"/slow.js\"></script>")).to start_with('ran')
  end

  describe 'a <link rel=expect>' do
    # A page whose parser comes to `#z` past two slow scripts.
    def page(link, body: '')
      "#{link}<body><div id=\"a\">text</div>#{body}<script src=\"/slow.js\"></script><script>log.push('before')</script><script src=\"/slow.js\"></script><div id=\"z\">end</div><script>log.push('after')</script><script src=\"/slow.js\"></script>"
    end

    it 'holds the page until the element it names is parsed' do
      expect(log_of(page('<link rel="expect" href="#z" blocking="render">'), count: 7).index('frame')).to be > 3
      expect(log_of(page('<link rel="expect" href="#a" blocking="render">'), count: 7).index('frame')).to be < 2
      expect(log_of(page('<link rel="expect" href="#z">'), count: 7).index('frame')).to                   be < 2
    end

    it 'waits for no element where it names none, and for one there is none of until the parse ends' do
      expect(log_of(page('<link rel="expect" href="" blocking="render">'), count: 7).index('frame')).to     be < 2
      expect(log_of(page('<link rel="expect" href="#none" blocking="render">'), count: 7).index('frame')).to be > 4
    end

    it 'is let go of as a script gives an element the name' do
      expect(log_of(page('<link rel="expect" href="#z" blocking="render">', body: "<script>a.id = 'z'</script>"), count: 7).index('frame')).to be < 2
    end

    it 'is a link type the document knows' do
      session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<body>text']] })
      session.visit '/'
      # (…Firefox, and HTML's list; Chrome says no, though it has it)
      expect(session.evaluate_script("document.createElement('link').relList.supports('expect')")).to be(true)
    end
  end

  # (…Chrome's figures; Firefox 162 says `non-blocking` of each)
  it 'tells of what blocked it in its Resource Timing entries' do
    page = <<~HTML
      <!DOCTYPE html><link rel="stylesheet" href="/head.css"><link rel="stylesheet" href="/print.css" media="print">
      <style>@import url(/import.css);</style>
      <script src="/head.js"></script><script async src="/async.js"></script><script async blocking="render" src="/asked.js"></script>
      <script type="module" src="/module.js"></script><script type="module" blocking="render" src="/asked_module.js"></script>
      <body><link rel="stylesheet" href="/body.css"><script src="/body.js"></script>
    HTML
    session = simulated_session(->(env) {
      next [200, {'content-type' => 'text/html'}, [page]] if env['PATH_INFO'] == '/'
      [200, {'content-type' => env['PATH_INFO'].end_with?('.js') ? 'text/javascript' : 'text/css'}, ['']]
    })
    session.visit '/'
    entries = session.evaluate_script("performance.getEntriesByType('resource').map((e) => [new URL(e.name).pathname, e.renderBlockingStatus])").to_h
    expect(entries.select {|_, status| status == 'blocking' }.keys).to contain_exactly('/head.css', '/import.css', '/head.js', '/asked.js', '/asked_module.js')
    expect(entries.size).to                                            eq(10)
  end

  # "If el is currently render-blocking, then set request's render-blocking to true", as its fetch begins.
  it 'tells so of an element taken out before its response, put back or not' do
    entries = lambda {|script|
      page    = %(<!DOCTYPE html><script>setTimeout(() => { #{script} }, 50)</script><link id="sheet" rel="stylesheet" href="/slow.css"><script id="script" async blocking="render" src="/slow.js"></script><body>text)
      session = simulated_session(lambda {|env|
        next [200, {'content-type' => 'text/html'}, [page]] if env['PATH_INFO'] == '/'

        sleep 0.2
        [200, {'content-type' => env['PATH_INFO'].end_with?('.js') ? 'text/javascript' : 'text/css'}, ['']]
      })
      session.visit '/'
      poll_until {
        found = session.evaluate_script("performance.getEntriesByType('resource').map((e) => e.renderBlockingStatus)")
        found if found.size == 2
      }
    }

    expect(entries.call('sheet.remove(); script.remove()')).to                               eq(%w[blocking blocking])
    expect(entries.call('const link = sheet; link.remove(); document.head.append(link)')).to eq(%w[blocking blocking])
  end

  # (HTML: a document is render-blocked while it "allows adding render-blocking elements", which it does whenever "the body
  # element of document is null"; neither engine has it so once the page was rendered)
  it 'goes on rendering a page that took its body out' do
    expect(log_of("<body>text<script>addEventListener('load', () => { document.body.remove(); requestAnimationFrame(() => log.push('again')); })</script>", count: 3)).to include('again')
  end
end
