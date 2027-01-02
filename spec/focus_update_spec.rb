require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/poll_until'

# The focus update steps as the engine runs them (focus_update.rs): what moves the focus, what blurs and focuses on the
# way, and when. Each figure Chrome's (2026-11-27) unless said otherwise.
RSpec.describe 'Focus update steps' do
  let(:popup) { '<!DOCTYPE html><meta charset="utf-8"><input id="p">' }
  let(:frame) { '<!DOCTYPE html><meta charset="utf-8"><input id="x"><button id="y">y</button>' }
  let(:page) {
    <<~HTML
      <!DOCTYPE html><meta charset="utf-8">
      <script>var log = []; function L(s) { log.push(s); }</script>
      <input id="a"><button id="b">b</button><fieldset id="fs"><input id="c"></fieldset>
      <a id="lnk" href="#t">to t</a><button id="before">before</button><div id="t">t</div><button id="after">after</button>
      <iframe id="fr" src="/frame"></iframe>
      <script>
        for (const id of ['a', 'b', 'c']) for (const t of ['focus', 'blur']) document.getElementById(id).addEventListener(t, () => L(id + ':' + t));
        window.addEventListener('blur', (e) => { if (e.target === window) L('win:blur'); });
      </script>
    HTML
  }
  let(:session) {
    pages = {'/frame' => frame, '/popup' => popup, '/' => page}
    simulated_session(->(env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [pages.fetch(env['PATH_INFO'], '')]] })
  }

  before { session.visit '/' }

  def raf(session)
    session.evaluate_async_script('const done = arguments[0]; requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 0)))')
  end

  # HTML runs the focus fixup in "update the rendering" — "It might also happen to an input element when the element gets
  # disabled" — and so does Chrome for an input's own `disabled`: the element stays the active one until then.
  it 'blurs a control disabled under the focus at the rendering update' do
    expect(session.evaluate_script("(a.focus(), log.length = 0, a.disabled = true, [document.activeElement.id, log.join()])")).to eq(['a', ''])
    raf(session)
    expect(session.evaluate_script('[document.activeElement.tagName, log.join()]')).to eq(%w[BODY a:blur])
  end

  # …a document the focus is not in has its focused area replaced silently: no event, the focus staying where it is.
  it "designates a frame document's viewport silently where the focus is elsewhere" do
    session.execute_script("fr.contentDocument.getElementById('x').focus(); a.focus(); log.length = 0; fr.contentDocument.getElementById('x').hidden = true")
    raf(session)
    expect(session.evaluate_script("[document.activeElement.id, fr.contentDocument.activeElement.tagName, log.join()]")).to eq(['a', 'BODY', ''])
  end

  # The user's keyboard shows the ring of what a click focused (Selectors 4: "If the user interacts with the page via
  # keyboard, the currently focused element should match :focus-visible").
  it 'shows the focus ring of a clicked button once a key is pressed' do
    session.click_button('b')
    expect(session.evaluate_script("b.matches(':focus-visible')")).to be(false)
    session.find(:css, '#b').send_keys(:shift)
    expect(session.evaluate_script("b.matches(':focus-visible')")).to be(true)
  end

  # A text control focused puts its document's selection before it (Firefox likewise since bug 2032191).
  it "moves the document's selection before a text control focused" do
    expect(session.evaluate_script("(() => { getSelection().collapse(document.body, 0); a.focus(); const r = getSelection().getRangeAt(0); return [r.startContainer.nodeName, r.startOffset === [...document.body.childNodes].indexOf(a), r.collapsed] })()")).to eq(['BODY', true, true])
  end

  # Tab past the last stop of the page — in its frame — leaves it, and the next Tab comes back in at its start (HTML
  # step 7: "unset the sequential focus navigation starting point").
  it 'comes back in at the start after Tab leaves the page from a frame' do
    session.execute_script("fr.contentDocument.getElementById('y').focus()")
    session.find(:css, 'body').send_keys(:tab)
    expect(session.evaluate_script('document.hasFocus()')).to be(false)
    session.find(:css, 'body').send_keys(:tab)
    expect(session.evaluate_script('[document.activeElement.id, document.hasFocus()]')).to eq(['a', true])
  end

  # A frame whose document has nothing to focus is a stop itself (Chrome and Firefox; WPT chrome-object-tab-focus-bug).
  it 'stops at a frame with nothing focusable in it, both ways' do
    session.execute_script(<<~'JS')
      document.body.innerHTML = '<input id=before><iframe id=empty srcdoc="<p>x"></iframe><input id=between><object id=object type="text/html" data="data:text/html,"></object><input id=after>';
      before.focus();
    JS
    stops = ->(key) { Array.new(4) { session.send_keys key; session.evaluate_script('document.activeElement.id') } }
    expect(stops.(:tab)).to eq(%w[empty between object after])
    expect(stops.(%i[shift tab])).to eq(%w[object between empty before])
  end

  # The starting point stays where the focused element was as it is removed: Tab goes on to what came after it, Shift+Tab
  # to what came before (Chrome and Firefox; WPT sequential-focus-navigation-starting-point).
  it 'goes on from where a focused element was removed' do
    session.execute_script('b.focus(); b.remove()')
    session.find(:css, 'body').send_keys(:tab)
    expect(session.evaluate_script('document.activeElement.id')).to eq('c')
    session.execute_script('c.focus(); c.remove()')
    session.find(:css, 'body').send_keys(%i[shift tab])
    expect(session.evaluate_script('document.activeElement.id')).to eq('a')
  end

  # …in a shadow tree too, and among what a slot is given (Firefox 162; Chrome 159 too, but for the rest of what the slot is
  # given, which it goes past).
  it 'goes on from where a focused element was removed in a shadow tree or a slot' do
    buttons = ->(ids) { ids.map {|id| "<button id=#{id}>#{id}</button>" }.join }
    page = ->(shadow, light = '') { "#{buttons.(%w[p])}<div id=h><template shadowrootmode=open>#{shadow}</template>#{light}</div>#{buttons.(%w[c])}" }
    walk = lambda {|html, *keys|
      s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=utf-8><body>#{html}"]] })
      s.visit '/'
      s.execute_script("const a = document.getElementById('a') ?? h.shadowRoot.getElementById('a'); a.focus(); a.remove()")
      s.driver.send_keys(keys)
      s.evaluate_script('(document.activeElement.shadowRoot?.activeElement ?? document.activeElement).id')
    }
    {
      page.(buttons.(%w[z a b]))                                        => %w[b z],
      page.('<slot></slot>', buttons.(%w[z a b]))                       => %w[b z],
      page.("#{buttons.(%w[s])}<slot></slot>#{buttons.(%w[t])}", buttons.(%w[a])) => %w[t s]
    }.each do |html, (after, before)|
      expect([walk.(html, :tab), walk.(html, :shift, :tab)]).to eq([after, before]), html
    end
  end

  # HTML "scroll to the fragment": "Run the focusing steps for target, with the Document's viewport as the fallback
  # target. Move the sequential focus navigation starting point to target." — the link loses the focus, and Tab goes on
  # from the target.
  it 'moves the focus and the starting point to the target of a fragment navigation' do
    session.click_link('to t')
    expect(session.evaluate_script('[location.hash, document.activeElement.tagName]')).to eq(['#t', 'BODY'])
    session.find(:css, 'body').send_keys(:tab)
    expect(session.evaluate_script('document.activeElement.id')).to eq('after')
  end

  # (…the viewport of a document the focus is not in takes it from none: Chrome 159 and Firefox 162, for a frame loaded at a
  # fragment and one navigated to one.)
  it 'leaves the focus with a field when a frame scrolls to what takes none' do
    frame   = '<!doctype html><meta charset=utf-8><div style="height:2000px"></div><p id=t>t'
    parent  = '<!doctype html><meta charset=utf-8><input id=o><iframe id=f></iframe><script>o.focus(); f.src = "/f#t"</script>'
    session = simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [env['PATH_INFO'] == '/f' ? frame : parent]] })
    state   = '[document.activeElement.id, document.hasFocus(), frames[0].document.hasFocus(), frames[0].scrollY > 0]'
    session.visit('/')
    poll_until { session.evaluate_script('frames[0].scrollY > 0') }
    expect(session.evaluate_script(state)).to eq(['o', true, false, true])
    session.execute_script("frames[0].scrollTo(0, 0); frames[0].location.hash = ''; frames[0].location.hash = 't'")
    expect(session.evaluate_script(state)).to eq(['o', true, false, true])
  end

  # A `focus` listener's own focus move ends the steps before `focusin` (Chrome, Firefox): a focus trap's `onfocus`.
  it 'fires no focusin at an element a focus listener took the focus from' do
    got = session.evaluate_script(<<~JS)
      (() => {
        const seen = [];
        for (const t of ['focus', 'focusin', 'blur', 'focusout']) b.addEventListener(t, () => seen.push(t));
        b.addEventListener('focus', () => b.blur());
        a.focus(); b.focus();
        return [seen.join(), document.activeElement.tagName];
      })()
    JS
    expect(got).to eq(%w[focus,blur,focusout BODY])
  end

  # A press on what takes no focus leaves no pointer-focused element: a script's focus after it shows its ring (Chrome,
  # Firefox), as one after a click on a button shows none.
  it "shows the ring of a script's focus after a click on the page's background" do
    session.find(:css, '#t').click
    expect(session.evaluate_script("(b.focus(), b.matches(':focus-visible'))")).to be(true)
    session.click_button('b')
    expect(session.evaluate_script("(before.focus(), before.matches(':focus-visible'))")).to be(false)
  end

  # A pop-up a user's click opens takes the system focus — the page's Window blurred — and gives it back as it closes,
  # the page's Window focused (Firefox; WPT document-has-system-focus). One a script opens with no activation leaves it.
  it 'gives the system focus to a pop-up a click opens, and takes it back as that one closes' do
    session.execute_script(<<~JS)
      window.addEventListener('focus', (e) => { if (e.target === window) L('win:focus'); });
      const o = document.createElement('button'); o.id = 'o'; o.textContent = 'open';
      o.onclick = () => { window.w = window.open('/popup', 'pop'); };
      document.body.append(o);
      window.quiet = window.open('/popup', 'quiet');
    JS
    expect(session.evaluate_script('[document.hasFocus(), log.join()]')).to eq([true, ''])
    session.click_button('open')
    expect(session.evaluate_script('[document.hasFocus(), w.document.hasFocus(), log.join()]')).to eq([false, true, 'win:blur'])
    session.execute_script('w.close()')
    expect(session.evaluate_script('[document.hasFocus(), log.join()]')).to eq([true, 'win:blur,win:focus'])
  end

  # …and one closing takes none back by a `focus()` in its own `blur` (Chrome 159 and Firefox 162, 2026-12-29).
  it 'blurs a pop-up that closes, whatever its blur handlers focus' do
    session.execute_script(<<~JS)
      const o = document.createElement('button'); o.id = 'o'; o.textContent = 'open';
      o.onclick = () => { window.w = window.open('/popup', 'pop'); };
      document.body.append(o);
    JS
    session.click_button('open')
    session.execute_script(<<~JS)
      const input = w.document.body.appendChild(w.document.createElement('input'));
      input.focus();
      for (const [name, target] of [['input', input], ['window', w]]) {
        for (const type of ['focus', 'blur']) target.addEventListener(type, (e) => { if (e.target === target) { L(name + ':' + type); w.focus(); } });
      }
      w.close();
    JS
    expect(session.evaluate_async_script('setTimeout(() => arguments[0]([document.hasFocus(), log.join()]), 100)')).to eq([true, 'win:blur,input:blur,window:blur'])
  end

  # "Flush autofocus candidates": "If doc's script-blocking style sheet set is not empty, then return" — the candidate
  # waits for the style sheet and takes the focus at the first rendering update after it.
  it 'holds an autofocus candidate while a style sheet blocks scripts' do
    slow = simulated_session(lambda {|env|
      if env['PATH_INFO'] == '/slow.css'
        sleep 0.5
        [200, {'content-type' => 'text/css'}, ['p { color: green }']]
      else
        [200, {'content-type' => 'text/html'}, [<<~HTML]]
          <!DOCTYPE html><meta charset="utf-8"><input id="f" autofocus>
          <script>var seen = []; (function frame() { seen.push(document.activeElement.tagName + ':' + document.styleSheets.length); if (seen.length < 3) requestAnimationFrame(frame); })();</script>
          <link rel="stylesheet" href="/slow.css"><script>seen.push('ran')</script>
        HTML
      end
    })
    slow.visit '/'
    expect(slow.evaluate_script('document.activeElement.id')).to eq('f')
    seen = slow.evaluate_script('seen')
    expect(seen).not_to include('INPUT:0')
  end

  # The driver's switch to a window is WebDriver's: it activates it — the system focus its, its Windows focused — so the
  # page's document has the focus back as `within_window` returns to it. A `noopener` pop-up a click opens, a window of
  # its own isolate, takes it from the page as one of the page's isolate does.
  it "gives the system focus to the window the driver switches to, and to a noopener pop-up a click opens" do
    session.execute_script(<<~JS)
      window.addEventListener('focus', (e) => { if (e.target === window) L('win:focus'); });
      for (const [id, features] of [['o1', ''], ['o2', 'noopener']]) {
        const o = document.createElement('button'); o.id = id; o.textContent = id;
        o.onclick = () => { window.open('/popup', id, features); };
        document.body.append(o);
      }
    JS
    w = session.window_opened_by { session.click_button('o1') }
    expect(session.evaluate_script('document.hasFocus()')).to be(false)
    session.within_window(w) { expect(session.evaluate_script('document.hasFocus()')).to be(true) }
    expect(session.evaluate_script('[document.hasFocus(), log.join()]')).to eq([true, 'win:blur,win:focus'])
    w2 = session.window_opened_by { session.click_button('o2') }
    expect(session.evaluate_script('document.hasFocus()')).to be(false)
    session.within_window(w2) { expect(session.evaluate_script('document.hasFocus()')).to be(true) }
    expect(session.evaluate_script('document.hasFocus()')).to be(true)
  end

  # "Scroll a target into view" walks every ancestor scrolling box, the documents of same-origin ancestor navigables
  # among them: an element focused in a frame low on a long page brings the page to it (Chrome).
  it "scrolls the parent document to an element focused or scrolled to in a frame" do
    tall = simulated_session(lambda {|env|
      body = env['PATH_INFO'] == '/inner' ? '<input id="x"><p id="y">y</p>' : '<div style="height:3000px"></div><iframe id="fr" src="/inner" style="height:100px"></iframe><div style="height:3000px"></div>'
      [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{body}"]]
    })
    tall.visit '/'
    expect(tall.evaluate_script("(fr.contentDocument.getElementById('x').focus(), scrollY > 2000)")).to be(true)
    expect(tall.evaluate_script("(scrollTo(0, 0), fr.contentDocument.getElementById('y').scrollIntoView(), scrollY > 2000)")).to be(true)
  end

  # `focus()` of the element focused already updates no focus, which HTML then neither indicates nor scrolls to ("If
  # focusUpdated is true …"): its ring as it was, whatever `focusVisible` (Chrome 159, Firefox 162).
  it 'leaves the ring of an element focused already' do
    session.click_button('b')
    got = session.evaluate_script(<<~JS)
      [{focusVisible: true}, null, {focusVisible: true}, {focusVisible: false}].map((options) => {
        options ? b.focus(options) : b.blur();
        return b.matches(':focus-visible');
      })
    JS
    expect(got).to eq([false, false, true, true])
  end

  # Tab selects the text of the `<input>` it goes to, which typing then replaces, before its `focus` is heard; it enters a
  # textarea, and an editing host, at the start of its text or where its caret was (Chrome 159, Firefox 162, 2026-12-31).
  it 'selects the text of the input Tab goes to, and enters a textarea at its start' do
    page = '<input id=a><input id=b value=abcd><input id=c type=number value=12><textarea id=d>abcd</textarea><textarea id=e>abcd</textarea><div id=f contenteditable>abcd</div>'
    tabbed = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ["<!DOCTYPE html><meta charset=\"utf-8\">#{page}"]] })
    tabbed.visit '/'
    tabbed.execute_script(<<~JS)
      e.setSelectionRange(2, 2);
      b.onfocus = () => { window.heard = [b.selectionStart, b.selectionEnd, b.selectionDirection]; };
    JS
    tabbed.find('#a').click
    5.times { tabbed.send_keys(:tab, '3') }
    expect(tabbed.evaluate_script('heard')).to eq([0, 4, 'forward'])
    expect(tabbed.evaluate_script('[b.value, c.value, d.value, e.value, f.textContent]')).to eq(%w[3 3 3abcd ab3cd 3abcd])
    # (…and again, whatever was selected of it)
    tabbed.execute_script("b.value = 'xyz'; b.setSelectionRange(1, 1)")
    tabbed.find('#c').click
    tabbed.send_keys(%i[shift tab])
    expect(tabbed.evaluate_script('[b.selectionStart, b.selectionEnd]')).to eq([0, 3])
  end
end
