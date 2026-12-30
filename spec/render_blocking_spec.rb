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
  # head; a `/slow…` resource is 200 ms coming, a script logging `ran`.
  def log_of(markup, count: 3)
    app = lambda {|env|
      path = env['PATH_INFO']
      sleep 0.2 if path.start_with?('/slow')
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

  it "renders a page ahead of a sheet its body has, in a shadow tree too" do
    expect(log_of('<body>text<link rel="stylesheet" href="/slow.css"><p>more')).to                                                     start_with('frame')
    expect(log_of('<body><div><template shadowrootmode="open"><link rel="stylesheet" href="/slow.css"><p>text</template></div>')).to start_with('frame')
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

  # (HTML: a document is render-blocked while it "allows adding render-blocking elements", which it does whenever "the body
  # element of document is null"; neither engine has it so once the page was rendered)
  it 'goes on rendering a page that took its body out' do
    expect(log_of("<body>text<script>addEventListener('load', () => { document.body.remove(); requestAnimationFrame(() => log.push('again')); })</script>", count: 3)).to include('again')
  end
end
