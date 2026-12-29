# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# When a document is asked whether it may be unloaded (HTML "check if unloading is canceled"). A script that navigates it —
# a Location's members, `navigation.navigate()` and `reload()`, an `open()` of a navigable there is, a frame's `src` —
# asks before the setter or the method returns, after the `navigate` event, as does `close()` of a pop-up: Chrome 159 and
# Firefox 162 alike, where HTML asks in parallel. A form's submission, a declarative refresh and a traversal ask in tasks of
# their own, in both. A hyperlink's Chrome asks at once and Firefox later: the text's way. (Measured 2026-12-27.)
RSpec.describe 'the time of beforeunload' do
  let(:requests) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      requests << env['PATH_INFO']
      body = case env['PATH_INFO']
             when '/start' then "#{logger('bu')}<a id=a href=/x>a</a><form id=f action=/x></form><iframe name=fr src=/f></iframe>"
             when '/f'     then "#{logger('fbu')}f"
             when '/p'     then logger('pbu')
             when '/n'     then "#{logger('nbu')}<script>L('new')</script>"
             when '/slow'
               sleep 0.3
               '/slow'
             when '/ref'   then "<p id=ref>#{env['HTTP_REFERER']}</p>"
             else env['PATH_INFO']
             end
      [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\"><body>#{body}"]]
    })
  }

  # …a page logging what happens to it, `window.handler` run by its `beforeunload` handler.
  def logger(name)
    <<~HTML
      <script>
        const L = (s) => { localStorage.log = (localStorage.log || '') + s + ' '; };
        addEventListener('beforeunload', (e) => { L('#{name}'); window.handler?.(e); });
        navigation.addEventListener('navigate', (e) => L('navigate:' + e.navigationType));
        navigation.addEventListener('navigateerror', (e) => L('error:' + e.error.name));
        function go(run) {
          queueMicrotask(() => L('micro'));
          setTimeout(() => L('timer'), 0);
          L('a');
          run();
          L('b');
        }
      </script>
    HTML
  end

  def log = session.evaluate_script("localStorage.log || ''").split

  before { session.visit('/start') }

  {
    'location.href ='       => ["location.href = '/x'", %w[a navigate:push bu fbu b micro]],
    'location.replace()'    => ["location.replace('/x')", %w[a navigate:replace bu fbu b micro]],
    'location.reload()'     => ['location.reload()', %w[a navigate:reload bu fbu b micro]],
    'navigation.navigate()' => ["navigation.navigate('/x')", %w[a navigate:push bu fbu b micro]],
    'navigation.reload()'   => ['navigation.reload()', %w[a navigate:reload bu fbu b micro]],
    "open(url, '_self')"    => ["open('/x', '_self')", %w[a navigate:push bu fbu b micro]],
    "a frame's location"    => ["frames[0].location.href = '/x'", %w[a navigate:push fbu b micro]],
    "a frame's reload()"    => ['frames[0].location.reload()', %w[a navigate:reload fbu b micro]],
    'open(url, frame)'      => ["open('/x', 'fr')", %w[a navigate:push fbu b micro]],
    "a frame's src"         => ["document.querySelector('iframe').src = '/x'", %w[a navigate:push fbu b micro]]
  }.each do |name, (js, expected)|
    it "asks before #{name} returns" do
      session.execute_script("go(() => { #{js} })")
      session.has_no_css?('absent')
      expect(log.first(expected.size)).to eq(expected)
      expect(log.count {|entry| entry.end_with?('bu') }).to eq(expected.count {|entry| entry.end_with?('bu') })
    end
  end

  {
    "a form's submission"   => 'f.submit()',
    'a declarative refresh' => "document.head.insertAdjacentHTML('beforeend', '<meta http-equiv=refresh content=\"0;url=/x\">')",
    'a hyperlink'           => 'a.click()'
  }.each do |name, js|
    it "asks by a later task for #{name}" do
      session.execute_script("go(() => { #{js} })")
      expect(session).to have_current_path(%r{\A/x})
      expect(log.index('bu')).to be > log.index('micro')
    end
  end

  it 'asks a pop-up before close() returns, and closes it by a task' do
    session.execute_script("w = open('/p', 'pp')")
    session.has_no_css?('absent')
    session.execute_script("localStorage.log = ''; go(() => { w.close(); L(String(w.closed)) })")
    expect(log.first(5)).to eq(%w[a pbu true b micro])
  end

  # The user declining the later of two leaves the first to go on: planned or its response awaited (both browsers).
  it 'goes on with the navigation under way where the user declines another' do
    session.find('body').click
    session.execute_script('let asked = 0; handler = (e) => { if (asked++) e.preventDefault(); }')
    session.dismiss_confirm { session.execute_script("location.href = '/x'; location.href = '/y'") }
    expect(session).to have_current_path('/x')
    expect(requests).to include('/x')
    expect(requests).not_to include('/y')
  end

  # …a link too, planned as the task ended or being taken by then — but a form's submission declined leaves the page where it is,
  # HTML's "set the ongoing navigation" and Chrome's, where Firefox goes on (2026-12-29).
  {
    'a link after a link'          => ["a.click(); b.click()", '/x'],
    'a link a task after a link'   => ["a.click(); setTimeout(() => b.click(), 0)", '/x'],
    'a link 30 ms after a link'    => ["a.href = '/slow'; a.click(); setTimeout(() => b.click(), 30)", '/slow'],
    'a link after a location'      => ["location.href = '/x'; b.click()", '/x'],
    'a form after a link'          => ["a.click(); f.submit()", '/start']
  }.each do |name, (js, path)|
    it "ends at #{path} where the user declines #{name}" do
      session.find('body').click
      session.execute_script(<<~JS)
        let asked = 0;
        handler = (e) => { if (asked++) e.preventDefault(); };
        const b = document.body.appendChild(Object.assign(document.createElement('a'), {href: '/y'}));
        f.action = '/z';
        window.run = () => { #{js} };
      JS
      session.dismiss_confirm { session.execute_script('setTimeout(run, 0)') }
      session.has_no_css?('absent')
      expect(session).to have_current_path(path)
      expect(requests - %w[/start /f]).to eq([path] - ['/start'])
    end
  end

  # …but none the user declined before.
  it 'stays where the user declines a link and, later, another' do
    session.find('body').click
    session.execute_script('handler = (e) => e.preventDefault()')
    2.times do
      session.dismiss_confirm { session.execute_script('setTimeout(() => a.click(), 0)') }
      session.has_no_css?('absent')
    end
    expect(session).to have_current_path('/start')
    expect(requests).not_to include('/x')
  end

  # …and so where a navigate listener cancels the later, one whose server takes its time on its way (both, 2026-12-29).
  {
    "location.href = '/y'"            => 'location',
    'a.click()'                       => 'a link',
    'f.submit()'                      => 'a form',
    "navigation.navigate('/y')"       => 'navigation.navigate()'
  }.each do |js, name|
    it "goes on with a slow navigation where #{name} after it is declined or canceled" do
      session.find('body').click
      session.execute_script('let asked = 0; handler = (e) => { if (asked++) e.preventDefault(); }')
      session.dismiss_confirm { session.execute_script("location.href = '/slow'; setTimeout(() => { #{js} }, 100)") }
      expect(session).to have_current_path('/slow')

      session.visit('/start')
      session.execute_script("location.href = '/slow'; setTimeout(() => { navigation.onnavigate = (e) => e.preventDefault(); #{js} }, 100)")
      expect(session).to have_current_path('/slow')
      expect(requests & %w[/x /y]).to eq([])
    end
  end

  it "goes on with a frame's slow navigation where the user declines another" do
    session.within_frame('fr') { session.find('body').click }
    session.execute_script('let asked = 0; frames[0].handler = (e) => { if (asked++) e.preventDefault(); }')
    session.dismiss_confirm do
      session.execute_script("frames[0].location = '/slow'; setTimeout(() => { frames[0].location = '/y' }, 100)")
      session.evaluate_async_script('setTimeout(arguments[0], 200)')
    end
    session.within_frame('fr') { expect(session).to have_text('/slow') }
    expect(requests).not_to include('/y')
  end

  # What a handler asks of the document being asked is ignored, unheard by its `navigation`: the navigation goes on.
  {
    'reload()'       => 'location.reload()',
    'a navigation'   => "location.href = '/y'",
    'stop()'         => 'stop()',
    'history.back()' => 'history.back()',
    'history.go(0)'  => 'history.go(0)'
  }.each do |name, js|
    it "ignores #{name} of a page's handler, and of a frame's" do
      session.execute_script("handler = () => { #{js} }; go(() => { location.href = '/x' })")
      expect(session).to have_current_path('/x')
      expect(log.first(6)).to eq(%w[a navigate:push bu fbu b micro])

      session.visit('/start')
      requests.clear
      session.execute_script("localStorage.log = ''; frames[0].handler = () => { frames[0].eval(#{js.to_json}) }; go(() => { frames[0].location.href = '/x' })")
      session.has_no_css?('absent')
      expect(session.evaluate_script('frames[0].location.pathname')).to eq('/x')
      expect(log.first(5)).to eq(%w[a navigate:push fbu b micro])
      expect(requests).to eq(%w[/x])
    end
  end

  it "goes no further where a frame's handler removes it" do
    session.execute_script("frames[0].handler = () => document.querySelector('iframe').remove(); go(() => { frames[0].location.href = '/x' })")
    session.has_no_css?('absent')
    expect(log.first(6)).to eq(%w[a navigate:push fbu error:AbortError b micro])
    expect(requests).not_to include('/x')
  end

  # What the navigation takes of the document that begins it is as it was before its handlers: a `blob:` URL's blob, the Referer.
  {
    "a page's location"  => ['location.href = url', 'handler'],
    "a frame's location" => ['frames[0].location.href = url', 'frames[0].handler'],
    "a frame's src"      => ["document.querySelector('iframe').src = url", 'frames[0].handler']
  }.each do |name, (js, handler)|
    it "loads the blob a handler revokes, of #{name}" do
      session.execute_script(<<~JS)
        url = URL.createObjectURL(new Blob(['<p>blob</p>'], {type: 'text/html'}));
        #{handler} = () => URL.revokeObjectURL(url);
        #{js};
      JS
      name.start_with?('a page') ? expect(session).to(have_css('p', text: 'blob')) : session.within_frame('fr') { expect(session).to have_css('p', text: 'blob') }
    end
  end

  # (…nor those of `navigate`, nor what the script goes on to do)
  it 'refers by the URL and the policy the document had as the navigation began' do
    push   = "history.pushState(null, '', '/handled')"
    policy = "document.head.insertAdjacentHTML('beforeend', '<meta name=referrer content=no-referrer>')"
    [
      "handler = () => { #{push} }; location.href = '/ref'",
      "handler = () => { #{policy} }; location.href = '/ref'",
      "navigation.onnavigate = () => { #{policy} }; location.href = '/ref'",
      "location.href = '/ref'; #{push}",
      "location.href = '/ref'; #{policy}"
    ].each do |js|
      session.visit '/start'
      session.execute_script(js)
      expect(session).to have_css('#ref', text: %r{/start\z})
    end
  end

  it 'leaves a frame the blob on its way to it, where the user declines another' do
    session.find('body').click
    session.find('iframe').click
    session.execute_script(<<~JS)
      [first, second] = ['first', 'second'].map((s) => URL.createObjectURL(new Blob([`<p>${s}</p>`], {type: 'text/html'})));
      let asked = 0;
      frames[0].handler = (e) => { if (asked++) e.preventDefault(); };
    JS
    session.dismiss_confirm { session.execute_script('frames[0].location.href = first; URL.revokeObjectURL(first); frames[0].location.href = second') }
    session.within_frame('fr') { expect(session).to have_css('p', text: 'first') }
  end

  # …and a script's navigation to the URL its document is at is a `replace`, a refresh's to it a `reload`.
  it 'tells a navigation to the URL it is at as a replace' do
    session.execute_script('go(() => { location.href = location.href })')
    session.has_no_css?('absent')
    expect(log).to include('navigate:replace')
    expect(log).not_to include('navigate:reload')
  end

  # A traversal under way ends no navigation begun after it before that has asked: the document hears of both, and is asked
  # by each, but for one a `navigate` listener cancels — Firefox and the text; Chrome asks for that one too (2026-12-28).
  {
    'a form'   => 'f.submit()',
    'a link'   => 'a.click()',
    'location' => "location.href = '/x'"
  }.each do |name, js|
    it "asks for a traversal and for #{name} after it" do
      session.visit('/p')
      session.visit('/start')
      session.execute_script("localStorage.log = ''; setTimeout(() => { history.back(); #{js} }, 0)")
      session.has_no_css?('absent')
      expect(log.count('bu')).to eq(2)
      expect(log).to include('navigate:push', 'navigate:traverse')
    end
  end

  # Each hyperlink's navigation asks, one another ends before the host has got to it too — a link, a form, `location`, a reload
  # or `stop()` after it, in its task or in a timer that comes first — and before the next is told to `navigation` (Chrome 159
  # and Firefox 162, 2026-12-28; the two of a form after a link, whose link's navigation Firefox goes on with, Chrome's).
  {
    'a.click(); a.click()'                              => %w[navigate:push bu navigate:push bu],
    'a.click(); a.click(); a.click()'                   => %w[navigate:push bu navigate:push bu navigate:push bu],
    "a.click(); location.href = '/y'"                   => %w[navigate:push bu navigate:push bu],
    'a.click(); f.submit()'                             => %w[navigate:push bu navigate:push bu],
    'a.click(); location.reload()'                      => %w[navigate:push bu navigate:reload bu],
    'a.click(); setTimeout(() => a.click(), 0)'         => %w[navigate:push bu navigate:push bu],
    'a.click(); stop()'                                 => %w[navigate:push bu],
    'f.submit(); f.submit()'                            => %w[navigate:push bu],
    "a.click(); location.hash = 'h'"                    => %w[navigate:push navigate:push bu]
  }.each do |js, asked|
    it "asks for each of #{js}" do
      session.execute_script("handler = () => {}; setTimeout(() => { #{js} }, 0)")
      session.has_no_css?('absent')
      expect(log.grep(/\A(?:navigate|bu\z)/)).to eq(asked)
    end
  end

  it 'asks for each of the links a traversal ends' do
    session.visit('/p')
    session.visit('/start')
    session.execute_script("localStorage.log = ''; setTimeout(() => { a.click(); history.back(); a.click() }, 0)")
    session.has_no_css?('absent')
    expect(log.count('bu')).to eq(3)
  end

  it 'asks a frame for each link into it, and a pop-up for each of its own' do
    session.execute_script("const l = document.createElement('a'); l.href = '/x'; l.target = 'fr'; l.click(); l.click()")
    session.has_no_css?('absent')
    expect(log.count('fbu')).to eq(2)
    expect(requests.count('/x')).to eq(1)

    session.execute_script("localStorage.log = ''; frames[0].location = '/f'; setTimeout(() => { const l = document.createElement('a'); l.href = '/x'; l.target = 'fr'; l.click(); document.querySelector('iframe').src = '/p' }, 200)")
    session.evaluate_async_script('setTimeout(arguments[0], 600)')
    expect(log.count('fbu')).to eq(2)

    session.execute_script("w = open('/p')")
    session.evaluate_async_script('setTimeout(arguments[0], 200)')
    session.execute_script("w.location = '/start'")
    session.evaluate_async_script('setTimeout(arguments[0], 200)')
    ['w.history.back(); w.f.submit()', 'w.f.submit(); w.history.back()', 'w.history.back(); w.a.click()'].each do |js|
      session.execute_script("localStorage.log = ''; #{js}")
      session.evaluate_async_script('setTimeout(arguments[0], 300)')
      expect(log.count('bu')).to eq(2), js
      session.execute_script("w.location = '/start'")
      session.evaluate_async_script('setTimeout(arguments[0], 200)')
    end
  end

  # …and before a window or a frame planned ahead of it has its document, that one's response in after the link was followed: a
  # frame asked in its own turn, and with the page once more (Chrome 159 and Firefox 162, 2026-12-28).
  {
    "open('/n'); a.click()"                                                           => %w[bu fbu new],
    "open('/n', '_blank', 'noopener'); a.click()"                                     => %w[bu fbu new],
    "const l = a.cloneNode(); Object.assign(l, {href: '/n', target: '_blank', rel: 'opener'}); l.click(); f.submit()" => %w[bu fbu new],
    "const l = a.cloneNode(); l.href = '/n'; l.target = 'fr'; l.click(); f.submit()"  => %w[fbu bu fbu],
    "const l = a.cloneNode(); l.href = '/n'; l.target = 'fr'; l.click(); a.click()"   => %w[fbu bu fbu]
  }.each do |js, order|
    it "asks before the document of #{js[0, 40]}… is made" do
      session.execute_script("setTimeout(() => { #{js} }, 0)")
      expect(session).to have_current_path('/x')
      expect(log.grep(/\A(?:f?bu|new)\z/).first(3)).to eq(order)
    end
  end

  # (…and a frame its `beforeunload` listener took out of it navigates it no more: Chrome 159 and Firefox 162, 2026-12-28)
  it 'is not navigated by the _top link of a frame its asking removed' do
    session.execute_script(<<~JS)
      const top = frames[0].document.body.appendChild(frames[0].document.createElement('a'));
      Object.assign(top, {href: '/y', target: '_top'});
      handler = () => document.querySelector('iframe')?.remove();
      a.click();
      top.click();
    JS
    expect(session).to have_current_path('/x')
    expect(requests).not_to include('/y')
  end

  it 'goes on with the second of two links whose first the user declines' do
    session.find('body').click
    session.execute_script('let asked = 0; handler = (e) => { if (!asked++) e.preventDefault() }')
    session.dismiss_confirm { session.execute_script("a.click(); f.action = '/y'; f.submit()") }
    expect(session).to have_current_path('/y')
  end
end
