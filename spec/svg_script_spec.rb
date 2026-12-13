# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# An SVG `<script>`: equivalent to HTML's (SVG 2 §15.9) — the HTML parser processes it at its end tag, or its
# self-closing start tag (HTML §13.2.6.5), an external one, its source its `href` or XLink `href`, blocking the parser;
# a script's one runs as it is connected, or is given a source or text. Every log is Chrome's 159 and Firefox's 162, but
# where it says otherwise.
RSpec.describe 'an SVG script element' do
  include PollUntil

  let(:session) {
    simulated_session(lambda {|env|
      case env['PATH_INFO']
      when '/page'    then [200, {'content-type' => 'text/html'}, [page_body]]
      when '/late.css' then sleep(0.1) && [200, {'content-type' => 'text/css'}, [':root { color: rgb(1, 2, 3) }']]
      when '/log.js'  then [200, {'content-type' => 'text/javascript'}, ["log('#{env['QUERY_STRING']}', document.currentScript?.id)"]]
      else [404, {'content-type' => 'text/plain'}, ['']]
      end
    })
  }
  attr_reader :page_body

  # The log of a page of `body`: `log(…)`'s arguments, a `+` after them once the parser is past `#end`.
  def log_of(body, head = '')
    @page_body = <<~HTML
      <!DOCTYPE html><meta charset=utf-8>#{head}
      <script>
        window.L = [];
        window.log = (...what) => L.push(what.join(' ') + (document.getElementById('end') ? '+' : ''));
        for (const type of ['load', 'error']) {
          document.addEventListener(type, (e) => { if (e.target.id) L.push(type + ' ' + e.target.id); }, true);
        }
        addEventListener('load', () => setTimeout(() => { window.done = true; }, 50));
      </script>
      <body>#{body}<div id=end></div>
    HTML
    session.visit '/page'
    expect(poll_until { session.evaluate_script('window.done === true') }).to be(true)
    session.evaluate_script('L')
  end

  describe 'the HTML parser comes to' do
    it 'runs at its end tag, past the style sheets that block it' do
      script = <<~JS
        log(document.currentScript.namespaceURI.slice(-3), !!document.getElementById('after'), getComputedStyle(document.documentElement).color);
      JS
      expect(log_of("<svg><script>#{script}</script><g id=after></g></svg>", '<link rel=stylesheet href=/late.css>')).to eq(['svg false rgb(1, 2, 3)'])
    end

    it 'blocks the parser on its href, or its xlink:href, as a script in HTML does on its src' do
      expect(log_of(<<~HTML)).to eq(['href a', 'load a', 'xlink b', 'load b', 'wins c', 'load c', 'closed d', 'load d', 'next'])
        <svg>
          <script id=a href="/log.js?href"></script>
          <script id=b xlink:href="/log.js?xlink"></script>
          <script id=c xlink:href="/log.js?loses" href="/log.js?wins"></script>
          <script id=d href="/log.js?closed" />
          <script>log('next')</script>
        </svg>
      HTML
    end

    it 'reads its href, its type, async and defer, and no src, language or nomodule' do
      log = log_of(<<~HTML)
        <svg>
          <script src="/log.js?src">log('text')</script>
          <script language=vbscript>log('language')</script>
          <script nomodule>log('nomodule')</script>
          <script type=text/plain>log('data')</script>
          <script type=module>log('module')</script>
          <script id=empty href="">log('empty')</script>
          <script id=gone href="/gone.js"></script>
          <script id=late defer href="/log.js?defer"></script>
        </svg>
      HTML
      # (…`defer` Firefox's: Chrome runs it at once)
      expect(log).to eq(['text', 'language', 'nomodule', 'error empty', 'error gone', 'module+', 'defer late+', 'load late'])
    end

    it 'runs its child text, entities and CDATA sections decoded, and what it writes' do
      expect(log_of(<<~HTML)).to eq(['entity true', 'cdata true', 'a', 'b', 'written', 'wrote'])
        <svg>
          <script>log('entity', 1 &lt; 2)</script>
          <script><![CDATA[log('cdata', 1 < 2)]]></script>
          <script>log('a');<tspan>log('in a child');</tspan>log('b')</script>
          <script>document.write('&lt;script>log("written")&lt;/script>'); log('wrote')</script>
        </svg>
      HTML
    end

    it 'runs none in MathML, nor one an end tag closes other elements on the way to' do
      expect(log_of("<math><script>log('math')</script></math><svg><script>log('open')<g></script></svg>")).to eq([])
    end
  end

  describe 'a script inserts' do
    def inserted(steps)
      log_of(<<~HTML)
        <svg id=svg></svg>
        <script>
          const svg = document.getElementById('svg');
          const make = (id) => Object.assign(document.createElementNS('http://www.w3.org/2000/svg', 'script'), {id});
          const XLINK = 'http://www.w3.org/1999/xlink';
          #{steps}
          log('inserted');
        </script>
      HTML
    end

    it 'runs an inline one as it is connected, or given text' do
      expect(inserted(<<~JS)).to eq(['a', 'b', 'inserted'])
        const a = make('a'), b = make('b');
        a.textContent = 'log("a")';
        svg.append(a, b);
        b.append('log("b")');
      JS
    end

    it 'runs an external one a task later, whether its href was there or is set' do
      log = inserted(<<~JS)
        const [a, b, c, d] = ['a', 'b', 'c', 'd'].map(make);
        a.setAttribute('href', '/log.js?connected');
        svg.append(a, b, c, d);
        b.setAttribute('href', '/log.js?set');
        c.setAttributeNS(XLINK, 'xlink:href', '/log.js?xlink');
        d.href.baseVal = '/log.js?IDL';
      JS
      expect(log.first).to eq('inserted')
      expect(log.drop(1).sort).to eq(['IDL d+', 'connected a+', 'load a', 'load b', 'load c', 'load d', 'set b+', 'xlink c+'])
    end

    it 'runs none for a src, and errors for an empty href' do
      expect(inserted(<<~JS)).to eq(['inserted', 'error b'])
        const a = make('a'), b = make('b');
        b.textContent = 'log("text")';
        b.setAttribute('href', '');
        svg.append(a, b);
        a.setAttribute('src', '/log.js?src');
      JS
    end
  end
end
