# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/engine_global'
require_relative 'support/session_teardown'

# What a user does to a select's options with the pointer and the keyboard (list_box.rs): which options it selects, and
# where in the order of the events. Measured with real input (CDP in Chrome 159, WebDriver BiDi in Firefox, 2026-12-23);
# both browsers', but where a comment says whose.
RSpec.describe 'a select under a user', :engine_global do
  html = <<~HTML
    <!DOCTYPE html><meta charset=utf-8>
    <style>body{margin:0} select{display:block}</style>
    <select id=many multiple size=10><option id=ma>alpha<option id=mb>beta<option id=mc>cat<option id=md disabled>dis<option id=me>egg
      <optgroup id=g label=group><option id=mf>fig<option id=mg>grape</optgroup></select>
    <select id=one size=6><option id=oa>alpha<option id=ob>beta<option id=oc disabled>cat<option id=od>dog</select>
    <select id=drop><option id=da>alpha<option id=db disabled>beta<option id=dc>cat<option id=dd hidden>cow<option id=de>dog</select>
    <select id=long multiple size=4>#{(0...12).map {|i| "<option id=l#{i}>#{'abcdefghijkl'[i]}#{i}" }.join}</select>
    <form id=f><select id=form multiple><option id=fa selected>a<option id=fb>b<option id=fc>c</select></form>
    <script>
      window.log = [];
      const picked = () => [...document.querySelectorAll('option')].filter((o) => o.selected && o.id !== 'da' && o.id !== 'fa').map((o) => o.id).join(',');
      for (const type of ['pointerdown', 'mousedown', 'focusin', 'pointerup', 'mouseup', 'input', 'change', 'click', 'dblclick', 'keydown', 'keypress', 'keyup'])
        document.addEventListener(type, (e) => log.push(type + '@' + (e.target.id || e.target.nodeName) + ' ' + picked()));
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' } }

  def picked = session.evaluate_script('picked()')
  def log = session.evaluate_script('log.splice(0)').map(&:strip)
  def notified = log.grep(/^(input|change)@/)
  def js(script) = session.execute_script(script)
  def scroll_top(id) = session.evaluate_script("Math.round(#{id}.scrollTop / #{id}.options[0].offsetHeight)")

  # The pointer pressed at the first, moved to each of the others and released at the last.
  def drag(*ids, **mods)
    js("ensure = (id) => { const r = document.getElementById(id).getBoundingClientRect(); return [Math.floor(r.x + r.width / 2), Math.floor(r.y + r.height / 2)]; }")
    act = lambda {|phase, id|
      session.evaluate_script("(() => { const [x, y] = ensure('#{id}'), s = RustyRacer.steps; s.pointerAction(#{phase}, s.pointerTargetAt(null, x, y), x, y, 0, #{mods.to_json}); })()")
    }
    act.call(1, ids.first)
    act.call(2, ids.first)
    ids.drop(1).each {|id| act.call(1, id) }
    act.call(4, ids.last)
  end

  describe 'the pointer in a list box' do
    # (…a click of an option at an offset, from its centre, as Capybara's action chain makes it: Selenium's element click
    # is a pick of its own)
    def press(id, *keys, y: 1) = session.find("##{id}").click(*keys, x: 1, y: y)

    it 'picks the option at the press, and fires input and change after the mouseup and before the click' do
      press 'mb'
      expect(log).to eq([
        'pointerdown@mb', 'mousedown@mb', 'focusin@many', 'pointerup@mb mb', 'mouseup@mb mb',
        'input@many mb', 'change@many mb', 'click@mb mb'
      ])
      press 'mb'
      expect(notified).to eq([])
    end

    it 'picks whatever a canceled click does, nothing after a canceled mousedown, and tells nothing after a canceled mouseup' do
      js("addEventListener('click', (e) => e.preventDefault())")
      press 'mb'
      expect([picked, notified]).to eq(['mb', ['input@many mb', 'change@many mb']])
      js("addEventListener('mouseup', (e) => e.preventDefault(), {once: true})")
      press 'mc'
      expect([picked, notified]).to eq(['mc', []])
      js("addEventListener('mousedown', (e) => e.preventDefault())")
      press 'me'
      expect([picked, notified]).to eq(['mc', []])
    end

    it 'toggles with Control and not with Meta, and extends from the anchor with Shift' do
      press 'ma'
      press 'mc', :control
      expect(picked).to eq('ma,mc')
      press 'ma', :control
      expect(picked).to eq('mc')
      press 'mg', :meta
      expect(picked).to eq('mg')
      press 'mc', :shift
      expect(picked).to eq('mc,me,mf,mg')
      # (…around the same anchor)
      press 'mg', :shift
      expect(picked).to eq('mg')
    end

    it 'extends from the first option selected where no gesture set an anchor, else from the one pressed' do
      press 'mc', :shift
      expect(picked).to eq('mc')
      js("many.selectedIndex = 1")
      press 'me', :shift
      expect(picked).to eq('mb,mc,me')
      js("mb.remove()")
      press 'mf', :shift
      expect(picked).to eq('mc,me,mf')
    end

    it 'picks nothing on a disabled option, a group or a blank area, nor with another button' do
      press 'mb'
      press 'md'
      press 'g', y: -20
      press 'many', y: session.evaluate_script('many.offsetHeight') / 2 - 5
      expect(log.grep(/^click/)).to eq(['click@mb mb', 'click@g mb', 'click@many mb'])
      session.find('#mc').right_click
      expect(picked).to eq('mb')
      expect(notified).to eq([])
    end

    it 'follows a drag, over what it can not pick, and back' do
      drag 'mb', 'mc', 'md', 'mf'
      expect([picked, notified]).to eq(['mb,mc,me,mf', ['input@many mb,mc,me,mf', 'change@many mb,mc,me,mf']])
      drag 'mb', 'mf', 'mc'
      expect(picked).to eq('mb,mc')
      drag 'me', 'mf', ctrlKey: true
      expect(picked).to eq('mb,mc,me,mf')
      drag 'mc', 'me', ctrlKey: true
      expect(picked).to eq('mb,mf')
      log
      # (…nothing told where it ends as it began: Chrome)
      drag 'oa', 'ob', 'od'
      drag 'od', 'ob', 'od'
      expect([picked, notified]).to eq(['mb,mf,od', ['input@one mb,mf,od', 'change@one mb,mf,od']])
    end

    # (…a press alone, and an arrow; one with Shift or Control held keeps them: Chrome)
    it 'drops an option that can not be picked with the rest' do
      js('md.selected = mf.selected = true; mf.hidden = true')
      press 'mc', :control
      expect(picked).to eq('mc,md,mf')
      press 'mb'
      expect(picked).to eq('mb')
      js('md.selected = true')
      session.find('#many').send_keys(:up)
      expect(picked).to eq('ma')
    end

    it 'drags no draggable element it is in for a selection' do
      js("const d = document.createElement('div'); d.draggable = true; one.before(d); d.append(one); d.ondragstart = () => log.push('dragstart')")
      session.find('#oa').drag_to(session.find('#od'))
      expect([picked, log.grep(/^(drag|input|change)/)]).to eq(['oa', ['dragstart', 'input@one oa', 'change@one oa']])
      js("one.parentNode.addEventListener('dragstart', (e) => e.preventDefault())")
      session.find('#ob').drag_to(session.find('#od'))
      expect(picked).to eq('ob')
      # (…by its blank area too, but not by its border: the WPT)
      js("one.size = 10; one.style.borderTop = '20px solid'; log.length = 0")
      session.find('#one').drag_to(session.find('#drop'))
      expect(log.grep('dragstart').size).to eq(1)
      js("one.size = 2; one.style.borderTopWidth = '200px'")
      session.find('#one').drag_to(session.find('#drop'))
      expect(log.grep('dragstart')).to eq([])
    end

    it 'follows no canceled mousemove' do
      js("addEventListener('mousemove', (e) => e.preventDefault())")
      drag 'mb', 'mf'
      expect(picked).to eq('mb')
    end

    # (…Chrome's is a picker, whose options each press toggles; Firefox's a list box of a row, which picks alone)
    it 'toggles in a multiple select of a display size of 1' do
      js('form.size = 1; f.reset()')
      press 'fa', y: 0
      expect(session.evaluate_script('form.selectedOptions.length')).to eq(0)
      press 'fa', y: 0
      expect(session.evaluate_script('form.selectedOptions.length')).to eq(1)
    end

    it 'forgets the anchor with a form reset' do
      press 'fb'
      js('f.reset()')
      js("fa.selected = false")
      press 'fc', :shift
      expect(picked).to eq('fc')
    end
  end

  # Selenium's `select`, `unselect` and `option.click` are WebDriver element clicks, played at the select of a drop-down,
  # `input` and `change` before the mouseup (geckodriver; ChromeDriver runs a script that fires `change`, no `input`, and
  # the mouse's events untrusted — the pointer's in neither).
  describe "a driver's pick" do
    it 'focuses and clicks the select of a drop-down, whose option gets no event' do
      expected = [
        'pointerdown@drop', 'mousedown@drop', 'focusin@drop', 'input@drop dc', 'change@drop dc', 'pointerup@drop dc', 'mouseup@drop dc', 'click@drop dc'
      ]
      session.find('#drop').select('cat')
      expect(log).to eq(expected)
      session.visit '/'
      session.find('#dc').click
      expect(log).to eq(expected)
    end

    it 'picks whatever the page cancels' do
      js("for (const type of ['mousedown', 'mouseup', 'click']) addEventListener(type, (e) => e.preventDefault())")
      session.find('#drop').select('cat')
      session.find('#many').select('beta')
      expect([picked, session.evaluate_script('document.activeElement.id')]).to eq(['mb,dc', 'many'])
    end

    it 'does nothing for an option selected already, or disabled' do
      session.find('#drop').select('alpha')
      session.find('#db').select_option
      session.find('#ma').unselect_option
      expect(log).to eq([])
    end

    # (…which Selenium refuses to: the driver's leniency, for a select a widget replaced)
    it 'picks an option no click reaches with no click' do
      js("drop.style.display = me.style.display = 'none'")
      session.find('#dc', visible: :all).select_option
      session.find('#me', visible: :all).select_option
      expect([picked, log]).to eq(['me,dc', ['input@drop dc', 'change@drop dc', 'input@many me,dc', 'change@many me,dc']])
    end

    # (…a page's own elements, picked by their clicks, whatever canceled the press: Chrome)
    it 'toggles the options of a select of base appearance at a click in them' do
      js("many.style.appearance = 'base-select'; mb.innerHTML = '<span id=inside>beta</span>'; many.addEventListener('mousedown', (e) => e.preventDefault())")
      session.find('#inside').click
      expect(log.last(4)).to eq(['mouseup@inside', 'click@inside', 'input@many mb', 'change@many mb'])
      session.find('#mc').click
      session.find('#inside').click
      expect(picked).to eq('mc')
    end

    it 'picks an option of a drop-down that is clipped away, or that the press disables' do
      js("drop.style.cssText = 'position:absolute;width:1px;height:1px;clip:rect(0 0 0 0);overflow:hidden'")
      session.find('#dc').click
      expect([picked, log.map {|entry| entry[/@(\w+)/, 1] }.uniq]).to eq(['dc', ['drop']])
      js('drop.onfocus = () => { drop.disabled = true }; drop.blur()')
      session.find('#de').click
      expect(picked).to eq('de')
    end

    it 'picks a hidden option of a multiple list box' do
      js('mb.hidden = true')
      session.find('#mb', visible: :all).click
      expect(picked).to eq('mb')
    end

    it 'leaves the anchor where a press set it' do
      session.find('#mb').click(x: 1, y: 1)
      session.find('#me').click
      session.find('#mf').click(:shift)
      expect(picked).to eq('mb,mc,me,mf')
    end

    it 'is over the select for the pointer at an option of a drop-down' do
      session.find('#dc').right_click
      expect(log.grep(/^(pointer|mouse)/).map {|entry| entry[/@(\w+)/, 1] }.uniq).to eq(['drop'])
    end

    it 'toggles an option of a multiple list box, and picks alone with keys held or at an offset' do
      session.find('#mb').click
      session.find('#mc').click
      expect(picked).to eq('mb,mc')
      session.find('#mb').click
      expect(picked).to eq('mc')
      session.find('#mf').click(:shift)
      expect(picked).to eq('mc,me,mf')
      session.find('#mb').double_click
      expect(picked).to eq('mb')
    end
  end

  describe 'the keyboard' do
    def keys(id, *keys) = session.find("##{id}").send_keys(*keys)

    it 'moves the pick of a drop-down along either axis, by its ends and by pages' do
      keys 'drop', :right
      expect(picked).to eq('dc')
      expect(log.drop(1)).to eq(['keydown@drop', 'input@drop dc', 'change@drop dc', 'keyup@drop dc'])
      # (…past the hidden one)
      keys 'drop', :down
      expect(picked).to eq('de')
      keys 'drop', :left
      expect(picked).to eq('dc')
      keys 'drop', :end
      expect(picked).to eq('de')
      keys 'drop', :home
      expect(picked).to eq('')
      keys 'drop', :page_down
      expect(picked).to eq('de')
      log
      keys 'drop', :down
      keys 'drop', %i[shift up]
      expect([picked, notified]).to eq(['de', []])
    end

    it 'goes nowhere back from a drop-down of none selected (Chrome)' do
      js('drop.selectedIndex = -1')
      keys 'drop', :up
      expect(session.evaluate_script('drop.selectedIndex')).to eq(-1)
    end

    it 'moves the pick of a list box along its block axis' do
      keys 'one', :down
      expect(picked).to eq('oa')
      keys 'one', :down, :down
      expect(picked).to eq('od')
      keys 'one', :left
      expect(picked).to eq('od')
      js("one.style.writingMode = 'vertical-rl'")
      keys 'one', :right
      expect(picked).to eq('ob')
      log
      js("one.addEventListener('keydown', (e) => e.preventDefault())")
      keys 'one', :home
      expect([picked, notified]).to eq(['ob', []])
    end

    it 'extends with Shift, moves off with Control and toggles with Space' do
      keys 'many', :down, :down
      expect(picked).to eq('mb')
      keys 'many', %i[shift down]
      keys 'many', %i[shift down]
      expect(picked).to eq('mb,mc,me')
      keys 'many', %i[shift up]
      expect(picked).to eq('mb,mc')
      log
      # (…a plain Space toggles only what Control moved to)
      keys 'many', :space
      expect([picked, notified]).to eq(['mb,mc', []])
      keys 'many', %i[control end]
      expect([picked, notified]).to eq(['mb,mc', []])
      keys 'many', :space
      expect([picked, notified]).to eq(['mb,mc,mg', ['input@many mb,mc,mg', 'change@many mb,mc,mg']])
    end

    it 'extends from the first of the options a page selected, keeping none of the rest' do
      js('ma.selected = me.selected = true')
      keys 'many', %i[shift down]
      expect(picked).to eq('ma,mb')
    end

    it 'selects all of a multiple list box with Control and A, and none of a single one' do
      keys 'many', [:control, 'a']
      expect([picked, notified]).to eq(['ma,mb,mc,me,mf,mg', ['input@many ma,mb,mc,me,mf,mg', 'change@many ma,mb,mc,me,mf,mg']])
      keys 'one', [:control, 'a']
      js('many.selectedIndex = -1')
      # (…nor with Meta, on Linux)
      keys 'many', [:meta, 'a']
      expect([picked, notified]).to eq(['', []])
    end

    it 'finds an option of a multiple list box by the text typed, and picks it alone' do
      session.find('#ma').click
      log
      keys 'many', 'g'
      expect([picked, notified]).to eq(['mg', ['input@many mg', 'change@many mg']])
    end

    it 'scrolls a list box to the option it moves to' do
      keys 'long', :end
      expect([picked, scroll_top('long')]).to eq(['l11', 8])
      keys 'long', :up, :up, :up
      expect(scroll_top('long')).to eq(8)
      keys 'long', :up
      expect([picked, scroll_top('long')]).to eq(['l7', 7])
      # (…a page a row short of the box's)
      keys 'long', :page_up
      expect([picked, scroll_top('long')]).to eq(['l4', 4])
      keys 'long', 'b'
      expect([picked, scroll_top('long')]).to eq(['l1', 1])
    end

    # (…as Firefox 162; Chrome 159 submits the form by its default button, at the keypress. HTML's "implicit submission"
    # is of "a text control", and leaves the rest to the platform: "if the user agent supports letting the user submit a
    # form implicitly (for example, on some platforms hitting the "enter" key while a text control is focused implicitly
    # submits the form)" — the user ruled for Firefox's, 2026-12-24)
    it 'submits no form at Enter in a list box' do
      js(<<~JS)
        f.append(Object.assign(document.createElement('button'), {textContent: 'go'}));
        f.addEventListener('submit', (e) => { e.preventDefault(); log.push('submit'); });
        document.getElementById('form').focus();
      JS
      log
      session.find('#form').send_keys(:enter)
      expect(log).to eq(['keydown@form', 'keypress@form', 'keyup@form'])
    end
  end
  describe 'scrolled by a script' do
    it 'shows the option a script selects, by an index, a value or the option itself' do
      js('long.selectedIndex = 7')
      expect(scroll_top('long')).to eq(4)
      # (…one in view already moves nothing)
      js('long.selectedIndex = 6')
      expect(scroll_top('long')).to eq(4)
      js("long.value = 'b1'")
      expect(scroll_top('long')).to eq(1)
      js('l1.selected = false; l11.selected = true')
      expect(scroll_top('long')).to eq(8)
      # (…of the last selection made before the box is looked at, the first of the options selected: Chrome)
      js('l0.selected = true')
      expect(scroll_top('long')).to eq(0)
      js('long.scrollTop = 1000; long.selectedIndex = 0')
      expect(scroll_top('long')).to eq(0)
    end

    it 'shows the option selected as the list box is first shown' do
      js("l9.setAttribute('selected', ''); const copy = long.cloneNode(true); copy.id = 'copy'; long.replaceWith(copy)")
      expect(scroll_top('copy')).to eq(6)
    end

    it 'shows it in a frame, laid out after its page' do
      js(<<~JS)
        const frame = document.createElement('iframe');
        frame.id = 'frame';
        frame.srcdoc = `<select id=s size=3>${Array.from({length: 12}, (_, i) => `<option${i === 9 ? ' selected' : ''}>${i}`).join('')}</select>`;
        document.body.append(frame);
      JS
      session.document.synchronize(2) do
        ready = session.evaluate_script("frame.contentDocument?.getElementById('s')?.options.length === 12 && document.body.offsetHeight > 0")
        raise Capybara::ElementNotFound unless ready
      end
      box = "frame.contentDocument.getElementById('s')"
      expect(session.evaluate_script("Math.round(#{box}.scrollTop / #{box}.options[0].offsetHeight)")).to eq(7)
    end

    it 'leaves what the user scrolled to at a pick there, and the page where it is' do
      js("long.scrollTop = long.options[0].offsetHeight * 5; long.options[0].selected = true; document.body.style.paddingTop = '3000px'")
      expect([scroll_top('long'), session.evaluate_script('scrollY')]).to eq([0, 0])
      js('long.scrollTop = long.options[0].offsetHeight * 5')
      session.find('#l6').click(:control)
      expect([picked, scroll_top('long')]).to eq(['l0,l6', 5])
    end
  end
end
