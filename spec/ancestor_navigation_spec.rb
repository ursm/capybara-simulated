# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'
require_relative 'support/poll_until'

# A frame's navigation of a window above it — `top.location = …`, `window.open(url, '_top')`, a link or a form with
# `target=_top` / `_parent` — which Chrome and Firefox refuse a frame of another origin that no user has clicked or typed
# in, over HTML, whose "allowed by sandboxing to navigate" asks about its sandboxing alone ("If source's active document's
# active sandboxing flag set does not have its sandboxed navigation browsing context flag set, then return true"): a
# deliberate departure (navigables.rs `ancestor_navigation_refused`). Where the two engines differ, HTML's answer stands.
# Each figure measured 2026-12-24 in Chrome 159 and Firefox 162, their pop-up blockers on.
RSpec.describe 'a frame navigating a window above it', :every_host_local do
  top     = 'http://shop.example'
  other   = 'http://ads.test'
  another = 'http://pay.test'
  # What the frame does, by name, to `url`.
  ways = {
    'location='           => 'top.location = url',
    'location.replace'    => 'top.location.replace(url)',
    'open _top'           => "return window.open(url, '_top') && 'window'",
    'open by name'        => "return window.open(url, 'shop') && 'window'",
    'link _top'           => "link('_top').click()",
    'form _top'           => "form('_top').submit()",
    'parent.location='    => 'parent.location = url',
    'open _parent'        => "return window.open(url, '_parent') && 'window'",
    'link _parent'        => "link('_parent').click()"
  }.freeze
  tools = <<~HTML
    <!DOCTYPE html><meta charset=utf-8><button id=b>go</button><script>
      const q = new URLSearchParams(location.search), url = q.get('url');
      const link = (target) => Object.assign(document.body.appendChild(document.createElement('a')), {href: url, target, textContent: 'x'});
      const form = (target) => Object.assign(document.body.appendChild(document.createElement('form')), {action: url, target});
      const act = () => { try { document.title = 'did ' + (() => { WAY })(); } catch (e) { document.title = (e instanceof DOMException) + ' ' + e.name; } };
      if (q.has('wait')) b.onclick = () => setTimeout(act, Number(q.get('wait'))); else onload = act;
    </script>
  HTML

  let(:requests) { [] }
  let(:console) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      host  = "http://#{env['HTTP_HOST']}"
      query = Rack::Utils.parse_query(env['QUERY_STRING'])
      requests << "#{host}#{env['PATH_INFO']}"
      body = case env['PATH_INFO']
      when '/page'  then "<!DOCTYPE html><meta charset=utf-8><script>name = 'shop'</script><button id=t>t</button><iframe id=f #{query['attrs']} src=\"#{query['src']}\"></iframe>"
      when '/mid'   then "<!DOCTYPE html><meta charset=utf-8><iframe id=g #{query['attrs']} src=\"#{query['src']}\"></iframe>"
      when '/first' then "<!DOCTYPE html><meta charset=utf-8><a id=b href=\"#{query['src']}\">next</a>"
      when '/frame' then tools.sub('WAY') { ways.fetch(query['way']) }
      else '<!DOCTYPE html><meta charset=utf-8>landed'
      end
      headers = {'content-type' => 'text/html', 'content-security-policy' => query['csp']}.compact
      [200, headers, [body]]
    }).tap {|s|
      browser = s.driver.browser
      allow(browser).to receive(:log_console).and_wrap_original {|log, *args| console << args.last.to_s; log.call(*args) }
    }
  }

  frame = ->(origin, way, to, **query) { "#{origin}/frame?#{Rack::Utils.build_query({way:, url: "#{to}/landed", **query})}" }
  page  = ->(src, **query) { "#{top}/page?#{Rack::Utils.build_query({src:, **query})}" }
  mid   = ->(origin, src, **query) { "#{origin}/mid?#{Rack::Utils.build_query({src:, **query})}" }

  # What the frame met (its title), and whether anything landed where it sent it.
  define_method(:outcome) do |*frames|
    said = poll_until {
      next 'landed' if requests.any? { |r| r.end_with?('/landed') }

      title = title_in(frames)
      title unless title.empty?
    }
    session.evaluate_async_script('setTimeout(arguments[0], 100)') unless said == 'landed'
    requests.any? {|r| r.end_with?('/landed') } ? 'landed' : said
  end

  def title_in(frames)
    in_frames(frames) { session.evaluate_script('document.title') }
  rescue Capybara::ElementNotFound, Capybara::Simulated::StaleElement
    # (…the page navigated meanwhile, its frame gone with it)
    ''
  end

  # (…which lasts five seconds)
  def pass_the_transient_activation = 3.times { session.evaluate_async_script('setTimeout(arguments[0], 1800)') }

  def in_frames(frames, &)
    return yield if frames.empty?

    session.within_frame(session.find(frames.first)) { in_frames(frames.drop(1), &) }
  end

  describe 'with no user activation' do
    # (…`open` of the page answers with its window all the same, Firefox and HTML's return value of a navigable chosen;
    # Chrome null)
    {
      'location='        => 'true SecurityError',
      'location.replace' => 'true SecurityError',
      'open _top'        => 'did window',
      'open by name'     => 'did window',
      'link _top'        => 'did undefined',
      'form _top'        => 'did undefined',
      'link _parent'     => 'did undefined'
    }.each do |way, said|
      it "refuses a cross-origin frame #{way}" do
        session.visit page.(frame.(other, way, another))
        expect(outcome('#f')).to eq(said)
        expect(session.current_url).to start_with("#{top}/page")
      end
    end

    it 'says so in the console where nothing is thrown' do
      session.visit page.(frame.(other, 'link _top', another))
      outcome('#f')
      expect(console).to include(a_string_matching(%r{\ABlocked navigating a window above the frame at 'http://ads\.test/frame.*' to 'http://pay\.test/landed'}))
    end

    it "is not given one by a click on the page around the frame" do
      session.visit page.(frame.(other, 'location=', another, wait: 0))
      session.find('#t').click
      in_frames(['#f']) { session.execute_script("b.dispatchEvent(new MouseEvent('click'))") }
      expect(outcome('#f')).to eq('true SecurityError')
    end

    it 'lets a frame of the same origin navigate the page, whatever is between them' do
      session.visit page.(frame.(top, 'location=', another))
      expect(outcome('#f')).to eq('landed')
      requests.clear
      session.visit page.(mid.(other, frame.(top, 'location=', another)))
      expect(outcome('#f', '#g')).to eq('landed')
    end

    # (…a frame of the page's site, but not its origin, too)
    it 'refuses a frame of the same site as the page' do
      session.visit page.(frame.('http://www.shop.example', 'location=', another))
      expect(outcome('#f')).to eq('true SecurityError')
    end

    # (…Chrome; Firefox refuses these too, so HTML decides)
    it "lets a cross-origin frame send the page to the page's own origin, or its registrable domain" do
      ['http://shop.example', 'http://www.shop.example'].each do |to|
        requests.clear
        session.visit page.(frame.(other, 'location=', to))
        expect(outcome('#f')).to eq('landed')
      end
    end

    # (…its own Content-Security-Policy's, or a cross-origin frame's of its, no grant: neither the page's to give)
    it "takes `allow-top-navigation` from a document of the page's origin alone" do
      tokens  = 'allow-scripts allow-same-origin allow-top-navigation'
      sandbox = "sandbox='#{tokens}'"
      inner   = frame.(other, 'location=', another)
      [
        [page.(frame.(other, 'location=', another, csp: "sandbox #{tokens}")), 'true SecurityError', '#f'],
        [page.(mid.(another, inner, attrs: sandbox)), 'true SecurityError', '#f', '#g'],
        [page.(mid.(top, inner, attrs: sandbox)), 'landed', '#f', '#g'],
        [page.(mid.(top, inner, csp: "sandbox #{tokens}")), 'landed', '#f', '#g'],
        [page.(mid.(another, inner), attrs: sandbox), 'landed', '#f', '#g'],
        [page.(mid.(another, inner), csp: "sandbox #{tokens}"), 'landed', '#f', '#g'],
        [page.(inner, csp: 'sandbox allow-scripts allow-top-navigation'), 'landed', '#f']
      ].each do |url, said, *frames|
        requests.clear
        session.visit url
        expect(outcome(*frames)).to eq(said), url
      end
    end

    # (…as the frame's document was made with it)
    it 'takes no notice of a `sandbox` changed since' do
      tokens = 'allow-scripts allow-same-origin allow-top-navigation'
      session.visit page.(frame.(other, 'location=', another, wait: 0), attrs: "sandbox='#{tokens}'")
      session.execute_script("f.removeAttribute('sandbox')")
      in_frames(['#f']) { session.execute_script('act()') }
      expect(outcome('#f')).to eq('landed')
      requests.clear
      session.visit page.(frame.(other, 'location=', another, wait: 0, csp: "sandbox #{tokens}"))
      session.execute_script("f.setAttribute('sandbox', '#{tokens}')")
      in_frames(['#f']) { session.execute_script('act()') }
      expect(outcome('#f')).to eq('true SecurityError')
    end

    it 'lets a sandboxed frame do what `allow-top-navigation` says' do
      session.visit page.(frame.(other, 'location=', another), attrs: "sandbox='allow-scripts allow-top-navigation'")
      expect(outcome('#f')).to eq('landed')
      requests.clear
      session.visit page.(frame.(other, 'location=', top), attrs: "sandbox='allow-scripts allow-top-navigation-by-user-activation'")
      expect(outcome('#f')).to eq('true SecurityError')
    end
  end

  describe 'with one' do
    ['location=', 'location.replace', 'open _top', 'open by name', 'link _top', 'form _top', 'link _parent'].each do |way|
      it "lets a cross-origin frame the user clicked in navigate the page by #{way}" do
        session.visit page.(frame.(other, way, another, wait: 0))
        in_frames(['#f']) { session.find('#b').click }
        expect(outcome('#f')).to eq('landed')
      end
    end

    # (…Chrome, which asks whether the frame ever had one, of a document of its site before it too; Firefox refuses both:
    # HTML decides)
    it 'lets one navigate the page long after the click, or from the next document of its site' do
      session.visit page.(frame.(other, 'location=', another, wait: 6000))
      in_frames(['#f']) { session.find('#b').click }
      pass_the_transient_activation
      expect(outcome('#f')).to eq('landed')
      requests.clear
      session.visit page.("#{other}/first?#{Rack::Utils.build_query(src: frame.(other, 'location=', another))}")
      in_frames(['#f']) { session.find('#b').click }
      expect(outcome('#f')).to eq('landed')
    end

    it 'asks `allow-top-navigation-by-user-activation` for a transient one' do
      sandbox = "sandbox='allow-scripts allow-top-navigation-by-user-activation'"
      session.visit page.(frame.(other, 'location=', another, wait: 0), attrs: sandbox)
      in_frames(['#f']) { session.find('#b').click }
      expect(outcome('#f')).to eq('landed')
      requests.clear
      session.visit page.(frame.(other, 'location=', another, wait: 6000), attrs: sandbox)
      in_frames(['#f']) { session.find('#b').click }
      pass_the_transient_activation
      expect(outcome('#f')).to eq('true SecurityError')
    end
  end

  # A frame between the page and the one that navigates it: its `location` refused even in the user's click (both), the rest
  # without one alone (with it Firefox lets them go on, Chrome does not).
  describe 'of a frame between it and the page' do
    it 'refuses a cross-origin frame its parent' do
      {'parent.location=' => 'true SecurityError', 'open _parent' => 'did null', 'link _parent' => 'did undefined'}.each do |way, said|
        session.visit page.(mid.(another, frame.(other, way, other)))
        expect(outcome('#f', '#g')).to eq(said)
      end
    end

    it "lets the user's click in it navigate its parent by a link or `open`, not by its location" do
      {'parent.location=' => 'true SecurityError', 'open _parent' => 'landed', 'link _parent' => 'landed'}.each do |way, said|
        requests.clear
        session.visit page.(mid.(another, frame.(other, way, other, wait: 0)))
        in_frames(%w[#f #g]) { session.find('#b').click }
        expect(outcome('#f', '#g')).to eq(said)
      end
    end

    it 'lets a frame of its origin navigate its parent' do
      session.visit page.(mid.(other, frame.(other, 'parent.location=', another)))
      expect(outcome('#f', '#g')).to eq('landed')
    end
  end
end
