# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/engine_global'
require_relative 'support/session_teardown'

# The pointer in a text control (pointer.rs `place_in_control`): a press places the caret in its value, a move of it, Shift
# or a second press selects there. Every figure Chrome 159's and Firefox 162's, but where an example says otherwise (real
# input, 2026-12-25).
RSpec.describe 'pressing a text control', :engine_global do
  value = 'hello world foo'
  html = <<~HTML
    <!DOCTYPE html><meta charset=utf-8>
    <style>
      * { margin: 0 }
      input, textarea { font: 16px/20px monospace; padding: 4px; border: 1px solid; display: block; box-sizing: content-box }
    </style>
    <input id=i size=30 value="#{value}"><textarea id=t rows=5 cols=30>#{value}\nsecond line here</textarea>
    <input id=empty placeholder="type here please"><input id=secret type=password value="#{value}">
    <input id=number type=number value=1234567890><button id=b>b</button>
    <script>
      window.L = [];
      const listen = () => ['select', 'selectionchange', 'selectstart'].forEach((type) => document.addEventListener(type, (e) => {
        L.push(e.target === document ? `document ${type}` : type);
      }, true));
      const selected = (el) => [el.selectionStart, el.selectionEnd, el.selectionDirection];
      // The pointer pressed at the first of the places in `el`, moved with the button held to each after, and released.
      const drag = (el, mods, ...places) => {
        const { left, top } = el.getBoundingClientRect(), s = RustyRacer.steps;
        const act = (phase, [x, y]) => s.pointerAction(phase, s.pointerTargetAt(null, left + x, top + y), left + x, top + y, 0, mods);
        act(1, places[0]); act(2, places[0]);
        for (const place of places.slice(1)) act(1, place);
        act(4, places.at(-1));
      };
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' } }

  def js(script) = session.execute_script(script)
  def value(script) = session.evaluate_script(script)
  def selected(id) = value("selected(document.getElementById('#{id}'))")
  # The point just right of the place `offset` characters in, on the line `line`.
  def at(offset, line = 0) = {x: (6 + 9.63 * offset).round, y: 14 + 20 * line}
  def click(id, offset, line = 0, **how) = session.find("##{id}").public_send(how.fetch(:by, :click), *how[:keys], **at(offset, line), offset: true)

  # (…Capybara's offsets are from the element's top left corner)
  around do |example|
    before, Capybara.w3c_click_offset = Capybara.w3c_click_offset, false
    example.run
  ensure
    Capybara.w3c_click_offset = before
  end

  %w[i t].each do |id|
    describe(id == 'i' ? 'an input' : 'a textarea') do
      it 'places the caret at the place pressed' do
        click id, 8
        expect(selected(id)).to eq([8, 8, 'forward'])
        session.send_keys('X')
        expect(value("#{id}.value")).to start_with('hello woXrld')
      end

      it "places it at the line's end past that" do
        click id, 27
        expect(selected(id).first(2)).to eq([15, 15])
      end

      it 'selects the word a double click is in, and none of the space it is past' do
        click id, 8, by: :double_click
        expect(selected(id)).to eq([6, 11, 'forward'])
        click id, 27, by: :double_click
        expect(selected(id)).to eq([12, 15, 'forward'])
      end

      it 'extends the selection from its anchor with Shift held' do
        click id, 2
        click id, 8, keys: [:shift]
        expect(selected(id)).to eq([2, 8, 'forward'])
        js "#{id}.setSelectionRange(4, 7, 'backward')"
        click id, 10, keys: [:shift]
        expect(selected(id)).to eq([7, 10, 'forward'])
        click id, 2, keys: [:shift]
        expect(selected(id)).to eq([2, 7, 'backward'])
      end

      # (…Firefox extends its last selection)
      it 'extends nothing with Shift as it focuses the control' do
        js "#{id}.setSelectionRange(4, 4)"
        click id, 10, keys: [:shift]
        expect(selected(id).first(2)).to eq([10, 10])
      end

      it 'selects what a drag passes over, to the end of the line it leaves by the side' do
        js "drag(#{id}, {}, [25, 14], [54, 14], [83, 14])"
        expect(selected(id)).to eq([2, 8, 'forward'])
        js "#{id}.setSelectionRange(0, 0); drag(#{id}, {}, [83, 14], [25, 14])"
        expect(selected(id)).to eq([2, 8, 'backward'])
        js "#{id}.setSelectionRange(0, 0); drag(#{id}, {}, [25, 14], [500, 14])"
        expect(selected(id)).to eq([2, 15, 'forward'])
        js "#{id}.setSelectionRange(0, 0); drag(#{id}, {}, [54, 14], [54, -8])"
        expect(selected(id)).to eq([0, 5, 'backward'])
      end

      it 'keeps what is selected where it is pressed, till the button is released' do
        js "#{id}.focus(); #{id}.setSelectionRange(4, 12); #{id}.onmouseup = () => L.push(selected(#{id}).slice(0, 2).join('-'))"
        click id, 8
        expect([value('L'), selected(id).first(2)]).to eq([['4-12'], [8, 8]])
      end

      it 'keeps it where that release is canceled, or the pointer dragged it, or is another button' do
        js "#{id}.focus(); #{id}.setSelectionRange(4, 12); drag(#{id}, {}, [83, 14], [93, 14], [83, 14])"
        expect(selected(id).first(2)).to eq([4, 12])
        click id, 8, by: :right_click
        expect(selected(id).first(2)).to eq([4, 12])
        js "#{id}.onmouseup = (e) => e.preventDefault()"
        click id, 8
        expect(selected(id).first(2)).to eq([4, 12])
      end

      it 'keeps what a listener of the release selects in its place' do
        %w[mouseup pointerup].each do |type|
          js "#{id}.focus(); #{id}.setSelectionRange(4, 12); #{id}.on#{type} = () => #{id}.select()"
          click id, 8
          expect(selected(id).first(2)).to eq([0, value("#{id}.value.length")])
          js "#{id}.on#{type} = null"
        end
      end

      it 'keeps what a focus listener selected, and replaces what was before' do
        js "#{id}.setSelectionRange(0, 15)"
        click id, 2
        expect(selected(id).first(2)).to eq([2, 2])
        js "#{id}.blur(); #{id}.onfocus = () => #{id}.select()"
        click id, 8
        expect(selected(id).first(2)).to eq([0, value("#{id}.value.length")])
        click id, 4
        expect(selected(id).first(2)).to eq([4, 4])
      end

      # (…another control's selection set as this one is focused — a formatter on blur — none of its own)
      it 'replaces what was before whatever another control selects' do
        js "#{id}.setSelectionRange(0, 15); number.focus(); number.onblur = () => { number.value = '12'; empty.setSelectionRange(0, 0) }"
        click id, 8
        expect(selected(id).first(2)).to eq([8, 8])
      end

      # (…Chrome's place for a listener of the press too: Firefox's is where the text is after those)
      it 'places it where it was pressed, whatever the focus and its listeners move' do
        js "document.head.insertAdjacentHTML('beforeend', '<style>:focus { padding-left: 50px }</style>')"
        click id, 8
        expect(selected(id).first(2)).to eq([8, 8])
        js "#{id}.blur(); #{id}.onfocus = () => document.body.prepend(Object.assign(document.createElement('div'), {style: 'height: 100px'}))"
        click id, 4
        expect(selected(id).first(2)).to eq([4, 4])
        js "#{id}.blur(); #{id}.onfocus = () => { #{id}.disabled = true }"
        click id, 8
        expect(selected(id).first(2)).to eq([8, 8])
      end

      it 'places it between characters, an emoji or a letter and its accent one' do
        js "#{id}.value = '\u{1f600}\u{1f600}e\u0301e\u0301abc'"
        places = (0..12).map {|n|
          session.find("##{id}").click(x: 6 + n * 8, y: 14, offset: true)
          selected(id).first
        }
        expect(places.uniq - [0, 2, 4, 6, 8, 9, 10, 11]).to eq([])
      end

      # (…Firefox keeps the caret of the listener)
      it 'moves the caret a focus listener set' do
        js "#{id}.onfocus = () => #{id}.setSelectionRange(3, 3)"
        click id, 8
        expect(selected(id).first(2)).to eq([8, 8])
      end

      it 'keeps what a click listener selects' do
        js "#{id}.onclick = () => #{id}.select()"
        click id, 8
        expect(selected(id).first(2)).to eq([0, value("#{id}.value.length")])
      end

      it 'places none where the press is prevented, or the control disabled' do
        js "#{id}.focus(); #{id}.setSelectionRange(3, 3); #{id}.onmousedown = (e) => e.preventDefault()"
        click id, 8
        expect(selected(id).first(2)).to eq([3, 3])
        js "#{id}.onmousedown = null; #{id}.disabled = true"
        click id, 8
        expect(selected(id).first(2)).to eq([3, 3])
      end

      it "takes the value a listener of the press set" do
        js "#{id}.onmousedown = () => { #{id}.value = 'abc' }"
        click id, 8
        expect(selected(id).first(2)).to eq([3, 3])
      end

      it 'places it in a read-only control, and one no user selects the text of' do
        js "#{id}.readOnly = true; #{id}.style.userSelect = 'none'"
        click id, 8
        expect(selected(id).first(2)).to eq([8, 8])
      end

      # (…no `selectstart` of either; the order of the two Firefox's)
      it 'tells the page: a selectionchange, the document none, and a select of some text' do
        js "listen()"
        click id, 8
        expect(session.evaluate_async_script('setTimeout(() => arguments[0](L.splice(0)), 50)')).to eq(['selectionchange'])
        click id, 2, keys: [:shift]
        expect(session.evaluate_async_script('setTimeout(() => arguments[0](L.splice(0)), 50)')).to match_array(%w[selectionchange select])
      end
    end
  end

  it "places it on the line pressed of a textarea, and its value's end below them" do
    click 't', 4, 1
    expect(selected('t').first(2)).to eq([20, 20])
    click 't', 2, 4
    expect(selected('t').first(2)).to eq([32, 32])
    js "t.value = '  hello  '"
    click 't', 2, 4
    expect(selected('t').first(2)).to eq([9, 9])
    session.find('#t').click(x: 30, y: 2, offset: true)
    expect(selected('t').first(2)).to eq([0, 0])
  end

  # (…of one no newline ends, Firefox's: Chrome's the line's end, 7, there too)
  it "places it at the end of a line past text of another direction than the line's, before its newline" do
    {
      ['rtl', 'abc def\\nxy']              => 7,
      ['rtl', "\u05d0\u05d1\u05d2 abc\\nxy"] => 7,
      ['ltr', "abc \u05d0\u05d1\u05d2\\nxy"] => 7,
      ['rtl', "\u05d0\u05d1\u05d2 abc"]      => 4,
      ['ltr', "abc \u05d0\u05d1\u05d2"]      => 4
    }.each do |(dir, text), at|
      js "t.dir = '#{dir}'; t.value = '#{text}'"
      session.find('#t').click(x: dir == 'rtl' ? 8 : 280, y: 14, offset: true)
      expect(selected('t').first).to eq(at)
    end
  end

  it 'places it by what a scrolled textarea shows' do
    js "t.value = Array.from({length: 20}, (_, i) => 'line' + (i + 10)).join('\\n'); t.scrollTop = 100"
    click 't', 3, 1
    expect(selected('t').first(2)).to eq([45, 45])
    expect(value('t.scrollTop')).to eq(100)
  end

  it 'tells the page of the caret of an empty control pressed twice' do
    changes = -> { session.evaluate_async_script('setTimeout(() => arguments[0](L.splice(0)), 50)') }
    js 'listen()'
    session.find('#empty').double_click
    expect(changes.call).to eq(['selectionchange'])
  end

  it 'tells the page nothing of a caret a key leaves where it is, nor of its direction' do
    changes = -> { session.evaluate_async_script('setTimeout(() => arguments[0](L.splice(0)), 50)') }
    js 'listen(); i.readOnly = true; i.focus()'
    changes.call
    session.send_keys(:left, :home, %i[shift left])
    expect(changes.call).to eq([])
    js 'i.readOnly = false; i.setSelectionRange(0, 0)'
    changes.call
    session.send_keys(%i[shift up])
    js "i.setSelectionRange(0, 0, 'forward')"
    expect(changes.call).to eq([])
  end

  it "places it at a control's start where its placeholder shows" do
    click 'empty', 6
    expect(selected('empty').first(2)).to eq([0, 0])
  end

  it 'places it in a control whose selection is no script\'s, and by the dots of a password' do
    click 'secret', 6
    expect(selected('secret').first(2)).to eq([6, 6])
    click 'number', 6
    session.send_keys('0')
    expect(value('number.value')).to eq('12345607890')
  end

  it "places it on the last line pressed at its bottom edge, and past that at the line's end" do
    js "t.value = i.value"
    session.find('#t').click(x: 54, y: 25, offset: true)
    expect(selected('t').first(2)).to eq([5, 5])
    session.find('#t').click(x: 54, y: 26, offset: true)
    expect(selected('t').first(2)).to eq([15, 15])
    js "t.style.textAlign = 'right'"
    session.find('#t').click(x: 54, y: 25, offset: true)
    expect(selected('t').first(2)).to eq([15, 15])
    js "t.value = 'aa\\n'"
    session.find('#t').click(x: 54, y: 25, offset: true)
    expect(selected('t').first(2)).to eq([3, 3])
  end

  # (…a read-only field's ArrowDown Firefox's: Chrome moves its caret to its start)
  it 'moves the caret of a field by the keys of lines, and of a read-only control by any' do
    moved = ->(id, key) {
      click id, 8
      session.send_keys(key)
      selected(id).first(2).uniq
    }
    expect(%i[up down home end].map {|key| moved.('i', key) }).to eq([[0], [15], [0], [15]])
    click 'i', 4
    session.send_keys(%i[shift down])
    expect(selected('i')).to eq([4, 15, 'forward'])
    js 'i.readOnly = t.readOnly = true'
    expect(%i[up down home end left right].map {|key| moved.('i', key) }).to eq([[0], [15], [0], [15], [7], [9]])
    expect(%i[up down home end left right].map {|key| moved.('t', key) }).to eq([[0], [24], [0], [15], [7], [9]])
    js "i.readOnly = false; i.setAttribute('list', 'l'); i.insertAdjacentHTML('afterend', '<datalist id=l><option>one<option>two</datalist>')"
    expect(%i[up down].map {|key| moved.('i', key) }).to eq([[0], [15]])
    js "number.focus(); number.value = 5"
    session.send_keys(:up)
    expect(value('number.value')).to eq('6')
  end

  # (…Firefox's page, all the lines a textarea shows: Chrome's is some of them less, and so is what it scrolls)
  it 'moves the caret of a textarea by a page, to its ends past them' do
    js "t.rows = 3; t.value = Array.from({length: 8}, (_, i) => 'line' + (i + 10)).join('\\n')"
    click 't', 4, 1
    expect(%i[page_down page_down page_up page_up page_up].map {|key|
      session.send_keys(key)
      selected('t').first
    }).to eq([32, 53, 32, 11, 0])
    js "t.value = 'a\\n\\n\\n\\nbbb'"
    click 't', 3
    session.send_keys(:page_down, :page_up)
    expect(selected('t').first).to eq(0)
    js "t.value = 'a\\nbbb\\ncc'"
    click 't', 3
    session.send_keys(:page_down, :page_down, :page_down, :up)
    expect(selected('t').first).to eq(4)
    js "t.value = 'a\\n'.repeat(8); t.setSelectionRange(0, 0); t.scrollTop = 80"
    session.send_keys(:page_up)
    expect(value('t.scrollTop')).to be < 5
    click 'i', 8
    session.send_keys(:page_down)
    expect(selected('i').first(2)).to eq([8, 8])
  end

  it 'goes line by line in a textarea laid out as a flex or a grid container too' do
    js "t.value = 'one\\ntwo\\nthree'"
    %w[block flex grid].each do |display|
      js "t.style.display = '#{display}'; t.focus(); t.setSelectionRange(2, 2)"
      expect(Array.new(3) { session.send_keys(:down); selected('t').first }).to eq([6, 10, 13]), display
    end
  end

  # (…an element clicked at its center, as WebDriver clicks it: Chrome's figure, Firefox's input a little narrower)
  it "places it at the center of a control clicked, where the keys go on from" do
    js "i.size = 10"
    session.find('#i').click
    session.find('#i').send_keys('X')
    expect(value('i.value')).to eq('hello wXorld foo')
  end
end
