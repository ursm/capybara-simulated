require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# The focus going into a frame, between frames and out of them: what hears of it, and what has it then. Every figure Chrome
# 159's and Firefox 162's (2026-12-28) unless said otherwise; a row is `page:event@target<relatedTarget`, with the page's
# `document.activeElement`, and `+` where its `document.hasFocus()`.
RSpec.describe 'Focus across frames' do
  let(:log) { <<~HTML }
    <!doctype html><meta charset=utf-8><script>
    const PAGE = top === window ? 'top' : location.pathname.slice(1);
    const name = (n) => n === window ? 'window' : n.id ? '#' + n.id : n.nodeName;
    if (top === window) { window.rows = []; addEventListener('message', (e) => rows.push(e.data)); }
    for (const type of ['focus', 'blur', 'focusin', 'focusout']) addEventListener(type, (e) => {
      const row = `${PAGE}:${type}@${name(e.target)}${e.relatedTarget ? '<' + name(e.relatedTarget) : ''} ${name(document.activeElement)}${document.hasFocus() ? '+' : ''}`;
      try { top.rows.push(row); } catch { top.postMessage(row, '*'); }
    }, true);
    </script>
  HTML
  let(:pages) {
    {
      '/'  => '<button id=a>a</button><input id=i><iframe id=f src=/f></iframe><iframe id=n src=/n></iframe><button id=z>z</button>',
      '/f' => '<input id=fi><button id=fb>fb</button><p id=fp>text</p>',
      '/n' => '<button id=nb>nb</button><iframe id=nf src=/m></iframe>',
      '/m' => '<input id=mi>'
    }
  }
  let(:session) { simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [log + pages.fetch(env['PATH_INFO'], '')]] }) }

  before { session.visit '/' }

  def heard(session = self.session)
    yield
    session.evaluate_script('rows.splice(0)')
  end

  def run(script)
    session.execute_script(script)
  end

  # A Window hears `focus` and `blur`, the container nothing — it is no `relatedTarget` either — where HTML's focus update
  # steps fire `focus` at the container, and no `blur` at the page's Window, whose document stays on the focus chain. The
  # `document.activeElement` of that `blur` is Chrome's, Firefox's the body.
  it 'tells the page and the frame of a click into it, between two of it and out of it' do
    session.click_button('a')
    session.evaluate_script('rows.splice(0)')
    into = heard { session.within_frame('f') { session.find('#fi').click } }
    expect(into).to eq([
      'top:blur@#a BODY+',
      'top:focusout@#a BODY+',
      'top:blur@window #f+',
      'f:focus@window BODY+',
      'f:focus@#fi #fi+',
      'f:focusin@#fi #fi+'
    ])
    expect(session.evaluate_script("[':focus', ':focus-within'].map((s) => document.querySelectorAll(s).length)")).to eq([0, 0])
    within = heard { session.within_frame('f') { session.find('#fb').click } }
    expect(within).to eq([
      'f:blur@#fi<#fb BODY+',
      'f:focusout@#fi<#fb BODY+',
      'f:focus@#fb<#fi #fb+',
      'f:focusin@#fb<#fi #fb+'
    ])
    out = heard { session.find('#i').click }
    expect(out).to eq([
      'f:blur@#fb BODY+',
      'f:focusout@#fb BODY+',
      'f:blur@window BODY',
      'top:focus@window BODY+',
      'top:focus@#i #i+',
      'top:focusin@#i #i+'
    ])
  end

  it 'tells them the same of Tab, and of a script' do
    into = ['top:blur@#i BODY+', 'top:focusout@#i BODY+', 'top:blur@window #f+', 'f:focus@window BODY+', 'f:focus@#fi #fi+', 'f:focusin@#fi #fi+']
    run 'i.focus(); rows.length = 0'
    expect(heard { session.send_keys :tab }).to eq(into)
    run 'i.focus(); rows.length = 0'
    expect(heard { run "frames[0].document.getElementById('fi').focus()" }).to eq(into)
    out = ['f:blur@#fi BODY+', 'f:focusout@#fi BODY+', 'f:blur@window BODY', 'top:focus@window BODY+', 'top:focus@#i #i+', 'top:focusin@#i #i+']
    expect(heard { session.send_keys %i[shift tab] }).to eq(out)
  end

  # The Window of a document between the two hears nothing: one has the focus at a time.
  it 'tells the windows of the documents the focus leaves and comes to alone' do
    run 'a.focus(); rows.length = 0'
    expect(heard { run "frames[1].frames[0].document.getElementById('mi').focus()" }).to eq([
      'top:blur@#a BODY+',
      'top:focusout@#a BODY+',
      'top:blur@window #n+',
      'm:focus@window BODY+',
      'm:focus@#mi #mi+',
      'm:focusin@#mi #mi+'
    ])
    expect(heard { run "frames[1].document.getElementById('nb').focus()" }).to eq([
      'm:blur@#mi BODY+',
      'm:focusout@#mi BODY+',
      'm:blur@window BODY',
      'n:focus@window BODY+',
      'n:focus@#nb #nb+',
      'n:focusin@#nb #nb+'
    ])
    expect(heard { run "frames[0].document.getElementById('fi').focus()" }).to eq([
      'n:blur@#nb BODY+',
      'n:focusout@#nb BODY+',
      'n:blur@window BODY',
      'f:focus@window BODY+',
      'f:focus@#fi #fi+',
      'f:focusin@#fi #fi+'
    ])
  end

  # `iframe.focus()`: Chrome tells the container, as HTML does, and Firefox doesn't. (Chrome fires the container's `focus` after
  # the frame's Window's, HTML down the chain.)
  it 'tells a frame that is itself focused, until the focus leaves it' do
    run 'a.focus(); rows.length = 0'
    expect(heard { run 'f.focus()' }).to eq([
      'top:blur@#a<#f BODY+',
      'top:focusout@#a<#f BODY+',
      'top:blur@window #f+',
      'top:focus@#f<#a #f+',
      'top:focusin@#f<#a #f+',
      'f:focus@window BODY+'
    ])
    expect(heard { run "frames[0].document.getElementById('fi').focus()" }).to eq(['f:focus@#fi #fi+', 'f:focusin@#fi #fi+'])
    expect(heard { run 'i.focus()' }).to eq([
      'f:blur@#fi BODY+',
      'f:focusout@#fi BODY+',
      'f:blur@window BODY',
      'top:blur@#f<#i BODY+',
      'top:focusout@#f<#i BODY+',
      'top:focus@window BODY+',
      'top:focus@#i<#f #i+',
      'top:focusin@#i<#f #i+'
    ])
  end

  # HTML's `window.focus()` "run[s] the focusing steps with current", its navigable: the focus comes out of a frame of it.
  it 'takes the focus out of a frame with window.focus(), and leaves an element of its own focused' do
    run "frames[0].document.getElementById('fi').focus(); rows.length = 0"
    expect(heard { run 'window.focus()' }).to eq(['f:blur@#fi BODY+', 'f:focusout@#fi BODY+', 'f:blur@window BODY', 'top:focus@window BODY+'])
    expect(heard { run 'a.focus(); window.focus()' }).to eq(['top:focus@#a #a+', 'top:focusin@#a #a+'])
  end

  # (…Firefox tells it as the frame goes, Chrome as the focus next moves; HTML has no event for it)
  it 'tells the page it has the focus back after the frame with it was removed' do
    run "frames[0].document.getElementById('fi').focus(); rows.length = 0"
    expect(heard { run 'f.remove(); a.focus()' }).to eq(['top:focus@window BODY+', 'top:focus@#a #a+', 'top:focusin@#a #a+'])
  end

  # …and the document between the two, which had not heard of the focus going through it, hears no `blur` without a `focus`.
  it 'tells a document it has the focus as its own frame goes, and nothing where the focus went past it' do
    nested = "frames[1].frames[0].document.getElementById('mi').focus(); rows.length = 0; frames[1].document.getElementById('nf').remove()"
    run nested
    expect(heard { run "frames[1].document.getElementById('nb').focus()" }).to eq(['n:focus@window BODY+', 'n:focus@#nb #nb+', 'n:focusin@#nb #nb+'])
    session.visit '/'
    run nested
    expect(heard { run 'i.focus()' }).to eq(['top:focus@window BODY+', 'top:focus@#i #i+', 'top:focusin@#i #i+'])
  end

  it 'keeps the focus in the frame as the page calls window.focus() in its blur' do
    run "a.focus(); rows.length = 0; addEventListener('blur', () => window.focus(), {once: true})"
    expect(heard { run "frames[0].document.getElementById('fi').focus()" }).to eq([
      'top:blur@#a BODY+',
      'top:focusout@#a BODY+',
      'top:blur@window #f+',
      'f:focus@window BODY+',
      'f:focus@#fi #fi+',
      'f:focusin@#fi #fi+'
    ])
  end

  # …nor in a frame's, as the focus goes on from it: to another frame, or to the document its frame is in.
  it 'lets the focus go on as a frame it leaves calls window.focus() of the page in its blur' do
    run "document.body.append(Object.assign(document.createElement('iframe'), {id: 'g', srcdoc: '<input id=gi>'}))"
    expect(session).to have_css('#g')
    session.within_frame('g') { expect(session).to have_css('#gi') }
    run "frames[0].document.getElementById('fi').focus(); frames[0].addEventListener('blur', () => window.focus()); rows.length = 0"
    expect(heard { run "frames[2].document.getElementById('gi').focus()" }).to eq([
      'f:blur@#fi BODY+',
      'f:focusout@#fi BODY+',
      'f:blur@window BODY'
    ])
    expect(session.evaluate_script('[document.activeElement.id, frames[2].document.activeElement.id]')).to eq(%w[g gi])
    run "const n = frames[1]; n.frames[0].document.getElementById('mi').focus(); n.frames[0].addEventListener('blur', () => window.focus())"
    run "frames[1].document.getElementById('nb').focus()"
    expect(session.evaluate_script('[document.activeElement.id, frames[1].document.activeElement.id]')).to eq(%w[n nb])
  end

  # Nor does a navigation of the page within its document take the focus out of a frame of it, where HTML focuses its viewport.
  it 'leaves the focus in a frame as the page goes to a fragment or intercepts a navigation' do
    run "document.body.append(Object.assign(document.createElement('p'), {id: 'para'})); frames[0].document.getElementById('fi').focus(); rows.length = 0"
    expect(heard { run "location.hash = 'para'" }).to eq([])
    run "navigation.onnavigate = (e) => e.intercept({handler: async () => {}}); navigation.navigate('#zz')"
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(session.evaluate_script('[rows.length, document.activeElement.id]')).to eq([0, 'f'])
  end

  # Where the reset of an intercepted navigation's focus comes to the viewport, a frame's document that has not the focus takes
  # it from none, but an autofocus delegate does; HTML brings it into the frame for both.
  it 'leaves the focus where it is as a frame intercepts a navigation of its own' do
    run "a.focus(); const w = frames[0]; w.navigation.onnavigate = (e) => e.intercept({handler: async () => {}}); w.navigation.navigate('#1')"
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(session.evaluate_script('document.activeElement.id')).to eq('a')
    run "frames[0].document.getElementById('fb').autofocus = true; frames[0].navigation.navigate('#2')"
    session.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(session.evaluate_script('[document.activeElement.id, frames[0].document.activeElement.id]')).to eq(%w[f fb])
  end

  # HTML gives a frame of another origin "focus-without-user-activation" by its `allow` alone (default allowlist 'self'); Chrome
  # and Firefox let it focus what is in it. `'none'` denies it in Chrome, as the text has it, Firefox reading no policy. Its
  # `autofocus` neither engine heeds, whatever `allow` says, nor that of a frame of the page's own origin in it.
  it 'lets a frame of another origin take the focus, but not with autofocus', :every_host_local do
    inner = "<input id=fi><script>addEventListener('message', () => fi.focus())</script>"
    page  = ->(attrs, src) { "<button id=a>a</button><iframe id=f #{attrs} src='https://b.focus.example.test/#{src}'></iframe>" }
    pages = {
      '/plain'  => page.('', 'f'),
      '/denied' => page.(%q(allow="focus-without-user-activation 'none'"), 'f'),
      '/auto'   => page.('allow="focus-without-user-activation *"', 'fa'),
      '/nested' => page.('', 'fn'),
      '/f'      => inner,
      '/fa'     => '<input autofocus>',
      '/fn'     => '<iframe src="https://a.focus.example.test/fa"></iframe>'
    }
    s = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [log + pages.fetch(env['PATH_INFO'], '')]] })
    s.visit 'https://a.focus.example.test/plain'
    s.execute_script('a.focus(); rows.length = 0; frames[0].postMessage(0, "*")')
    s.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(s.evaluate_script('rows')).to eq([
      'top:blur@#a BODY+',
      'top:focusout@#a BODY+',
      'top:blur@window #f+',
      'f:focus@window BODY+',
      'f:focus@#fi #fi+',
      'f:focusin@#fi #fi+'
    ])
    s.visit 'https://a.focus.example.test/denied'
    s.execute_script('a.focus(); frames[0].postMessage(0, "*")')
    s.evaluate_async_script('setTimeout(arguments[0], 50)')
    expect(s.evaluate_script('document.activeElement.id')).to eq('a')
    %w[auto nested].each do |path|
      s.visit "https://a.focus.example.test/#{path}"
      s.evaluate_async_script('setTimeout(arguments[0], 50)')
      expect(s.evaluate_script('document.activeElement.nodeName')).to eq('BODY')
    end
  end
end
