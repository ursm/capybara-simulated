# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# The keys and the presses a date or time control's fields, a number field's spinner and a range take
# (temporal_fields.rs, input_value.rs `stepped`), held to Chrome 159 and Firefox 162 (2026-12-26): each value is both's,
# but where a comment says whose it is.
RSpec.describe 'field keys' do
  def session_of(body)
    html = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><style>* { margin: 0 }</style>#{body}<script>
        window.L = [];
        for (const t of ['beforeinput', 'input', 'change']) {
          document.addEventListener(t, (e) => L.push([t, e.target.value, e.inputType, e.data].filter(Boolean).join(' ')), true);
        }
      </script>
    HTML
    simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' }
  end

  # What a field has once `keys` are pressed in it — the value, and `bad` where its fields make none.
  def after_keys(field, *keys)
    s = session_of("<input id=f #{field}><input id=after>")
    s.find('#f').send_keys(*keys)
    s.evaluate_script("f.value + (f.validity.badInput ? 'bad' : '')")
  end

  # A click on the field `x` and `y` px from its corner. (…Capybara's offsets are from the middle)
  def press(s, x, y)
    width, height = s.evaluate_script('(({width, height}) => [width, height])(f.getBoundingClientRect())')
    s.find('#f').click(x: x - (width / 2), y: y - (height / 2))
  end

  def log(s) = s.evaluate_script('L.splice(0)')

  describe 'a date or time control' do
    it 'steps the field the keys are at, and that alone', :aggregate_failures do
      {
        ['type=date value=2026-03-15', :up]                                   => '2026-04-15',
        ['type=date value=2026-03-15', :down]                                 => '2026-02-15',
        ['type=date value=2026-12-15', :up]                                   => '2026-01-15',
        ['type=date value=2026-03-31', :right, :up]                           => '2026-03-01',
        ['type=date value=2026-03-15', :right, :right, :up]                   => '2027-03-15',
        ['type=date value=2026-03-15', :right, :right, :right, :left, :up]    => '2026-03-16',
        ['type=date value=2026-04-30', :right, :up]                           => 'bad',
        ['type=time value=11:30', :up]                                        => '12:30',
        ['type=time value=12:00', :up]                                        => '13:00',
        ['type=time value=11:59', :right, :up]                                => '11:00',
        ['type=time value=11:30', :right, :right, :up]                        => '23:30',
        ['type=datetime-local value=2026-03-15T11:30', :right, :right, :right, :up] => '2026-03-15T12:30'
      }.each do |(field, *keys), value|
        expect(after_keys(field, *keys)).to eq(value), "#{field} #{keys}"
      end
      # (Chrome: Firefox shows a month or a week as text)
      expect(after_keys('type=month value=2026-03', :up)).to eq('2026-04')
      expect(after_keys('type=week value=2026-W10', :right, :down)).to eq('2025-W10')
    end

    # (…HTML: "The step attribute indicates the granularity that is expected (and required) of the value", `min` and `max`
    # "the allowed range of values for the element". Chrome steps in them, where the fields above are the limit's; Firefox
    # as if they were not there. What is typed neither holds back)
    it 'steps within its min and max, and by its step', :aggregate_failures do
      {
        ['type=date value=2026-03-20 min=2026-03-10 max=2026-03-20', :right, :up]        => '2026-03-10',
        ['type=date value=2026-03-20 min=2026-03-10 max=2026-03-20', :up]                => '2026-03-20',
        ['type=date value=2026-05-20 min=2026-03-10 max=2026-05-20', :up]                => '2026-03-20',
        ['type=date value=2026-05-20 min=2025-03-10 max=2026-05-20', :right, :right, :up] => '2025-05-20',
        ['type=date value=2026-03-20 min=2026-03-10 max=2026-03-20', :right, '25']       => '2026-03-25',
        ['type=time value=11:30 step=900', :right, :up]                                  => '11:45',
        ['type=time value=11:30 min=09:00 max=17:00', :right, :right, :up]               => '23:30'
      }.each do |(field, *keys), value|
        expect(after_keys(field, *keys)).to eq(value), "#{field} #{keys}"
      end
    end

    it 'takes the digits and the letters of its fields, one key at a time', :aggregate_failures do
      {
        ['type=date', '03152026']                          => '2026-03-15',
        ['type=date', '4', '5', '2026']                    => '2026-04-05',
        ['type=date', '3/15/2026']                         => '2026-03-15',
        ['type=date value=2026-03-15', '13']               => '2026-12-15',
        ['type=date value=2026-03-15', :space, 'x']        => '2026-03-15',
        ['type=date', '0315']                              => 'bad',
        ['type=date value=2026-03-15', :backspace]         => 'bad',
        ['type=date value=2026-03-15', :right, :delete]    => 'bad',
        ['type=time', '1130p']                             => '23:30',
        ['type=time', '1130a']                             => '11:30',
        ['type=time', '1900']                              => '19:00',
        ['type=time', '0', :tab, '30a']                    => '00:30',
        ['type=time value=11:30', :right, :right, 'p']     => '23:30',
        ['type=date value=2026-03-15 readonly', :up, '4']  => '2026-03-15'
      }.each do |(field, *keys), value|
        expect(after_keys(field, *keys)).to eq(value), "#{field} #{keys}"
      end
      # (Chrome: a month by its name's first letters)
      expect(after_keys('type=month value=2026-03', 'ju')).to eq('2026-06')
      expect(after_keys('type=month value=2026-03', :space)).to eq('2026-03')
    end

    # (…a page writing the value back as it is typed, and a value the field has none of for a digit)
    it 'goes on with what was typed as its value is written or gone', :aggregate_failures do
      {
        ['type=date oninput="this.value = this.value"', '03152026']                                => '2026-03-15',
        ['type=time value=13:05:07 min=06:00', '02']                                               => '14:05:07',
        ['type=time value=13:05:07 min=06:00', :tab, :backspace, '07']                             => '13:07:07',
        ['type=datetime-local value=2026-03-15T13:05:07 min=2026-01-01T00:00', '0214']             => '2026-02-14T13:05:07',
        ['type=month value=2026-03', "\u212a"]                                                     => '2026-03',
        ['type=number value=500 onbeforeinput="this.type = `text`"', :up]                          => '500',
        # (…a year from the limit that way, else this one: Chrome. Firefox's from today)
        ['type=date min=2020-01-01', '0101', :up]                                                  => '2020-01-01',
        ['type=date max=2030-01-01', '0101', :down]                                                => '2030-01-01'
      }.each do |(field, *keys), value|
        expect(after_keys(field, *keys)).to eq(value), "#{field} #{keys}"
      end
    end

    # (…Firefox's a time then too)
    it 'has nothing half filled in once its type is another' do
      s = session_of('<input id=f type=date>')
      s.find('#f').send_keys('09')
      got = %w[month time date].map {|type| s.evaluate_script("(f.type = '#{type}', f.validity.badInput)") }
      expect(got).to eq([false, false, false])
    end

    # (…as Selenium's Element Clear of a field with a value leaves it, blurred, in both browsers; one of an empty field they do
    # nothing for, half filled in or not)
    it 'takes the keys from its first field on once it is cleared' do
      ['', ' value=2026-01-02'].each do |value|
        s     = session_of("<input id=f type=date#{value}>")
        field = s.find('#f')
        field.send_keys '09'
        field.set ''
        field.send_keys '03152026'
        expect(field.value).to eq('2026-03-15')
      end
    end

    # (…a value sent whole: geckodriver's, which sets it; ChromeDriver types it into the fields)
    it 'takes a value sent whole' do
      {'date' => '2026-03-15', 'time' => '13:45', 'month' => '2026-03', 'week' => '2026-W07', 'datetime-local' => '2026-03-15T13:45'}.each do |type, value|
        expect(after_keys("type=#{type}", value)).to eq(value)
        s = session_of("<input id=f type=#{type} value=#{value.sub('2026', '2025').sub('13:', '14:')}><input id=after>")
        s.find('#f').send_keys(value, :tab)
        expect(s.evaluate_script('[f.value, document.activeElement.id]')).to eq([value, 'after'])
        expect(log(s).last(2)).to match([/\Ainput #{value} insertText/, "change #{value}"])
      end
    end

    it 'says input and change where its value is another, and nothing before' do
      s = session_of('<input id=f type=date value=2026-03-15><input id=e type=date>')
      s.find('#f').send_keys(:up, :right, :up)
      expect(log(s)).to eq(['input 2026-04-15', 'change 2026-04-15', 'input 2026-04-16', 'change 2026-04-16'])
      s.find('#f').send_keys(:backspace, :backspace)
      expect(log(s)).to eq(%w[input change])
      s.find('#e').send_keys('0315')
      expect(log(s)).to eq([])
    end

    # (…its picker's button the last of them, which a control no user edits has not)
    it 'is tabbed through field by field' do
      focus = ->(field, *keys) {
        s = session_of("<input id=before><input id=f #{field}><input id=after>")
        s.find('#f').send_keys(*keys)
        s.evaluate_script('document.activeElement.id + " " + f.value')
      }
      expect(focus.('type=date value=2026-03-15', :tab, :up)).to eq('f 2026-03-16')
      expect(focus.('type=date value=2026-03-15', :tab, :tab, :tab, :up)).to eq('f 2026-03-15')
      expect(focus.('type=date value=2026-03-15', :tab, :tab, :tab, :tab)).to eq('after 2026-03-15')
      expect(focus.('type=date value=2026-03-15 readonly', :tab, :tab, :tab)).to eq('after 2026-03-15')
      expect(focus.('type=date value=2026-03-15', :tab, [:shift, :tab], :up)).to eq('f 2026-04-15')
      expect(focus.('type=date value=2026-03-15', [:shift, :tab])).to eq('before 2026-03-15')
      s = session_of('<input id=f type=date value=2026-03-15><input id=after>')
      s.find('#after').send_keys([:shift, :tab])
      s.send_keys([:shift, :tab], :up)
      expect(s.evaluate_script('f.value')).to eq('2027-03-15')
    end

    it 'begins at its first field each time it is focused, and at the one pressed', :aggregate_failures do
      s = session_of('<input id=f type=date value=2026-03-15 style="width:140px"><input id=after>')
      step = ->(x) {
        s.execute_script("f.value = '2026-03-15'; after.focus()")
        press s, x, 8
        s.send_keys(:up)
        s.evaluate_script('f.value')
      }
      expect([10, 40, 70, 130].map(&step)).to eq(%w[2026-04-15 2026-03-16 2027-03-15 2026-04-15])
      s.find('#f').send_keys(:right)
      s.execute_script("after.focus(); f.focus(); f.value = '2026-03-15'")
      s.send_keys(:up)
      expect(s.evaluate_script('f.value')).to eq('2026-04-15')
      # (…a value a script sets leaves the keys where they are)
      s.execute_script("f.onkeydown = () => { f.value = '2020-01-01' }")
      s.send_keys(:right, :up)
      expect(s.evaluate_script('f.value')).to eq('2020-01-02')
    end

    # `:invalid` and `required` follow what is filled in.
    it 'is invalid half filled in' do
      s = session_of('<style>:invalid { color: rgb(255, 0, 0) }</style><input id=f type=date>')
      state = -> { s.evaluate_script('[f.validity.badInput, f.matches(":invalid"), getComputedStyle(f).color]') }
      expect(state.()).to eq([false, false, 'rgb(0, 0, 0)'])
      s.find('#f').send_keys('03')
      expect(state.()).to eq([true, true, 'rgb(255, 0, 0)'])
      s.execute_script("f.value = ''")
      expect(state.()).to eq([false, false, 'rgb(0, 0, 0)'])
      s.find('#f').send_keys('0')
      s.execute_script('f.blur()')
      expect(state.().first).to be(true)
    end

    # (…that types in it or goes to another field, not for one that steps it)
    it 'comes into view for a key' do
      s = session_of('<div style="height:1500px"></div><input id=f type=date value=2026-03-15><div style="height:1500px"></div>')
      {right: 1120..1180, '4' => 1120..1180, up: 0..0, left: 0..0}.each do |key, places|
        s.execute_script('document.activeElement.blur(); f.focus({preventScroll: true}); scrollTo(0, 0)')
        s.send_keys(key)
        expect(places).to cover(s.evaluate_script('scrollY')), key.to_s
      end
    end
  end

  describe 'a number field\'s spinner' do
    spin = '<input id=f type=number value=5 max=6 style="width:100px;height:30px">'

    it 'steps the value by a press on a half of it, a beforeinput first' do
      s = session_of(spin)
      press s, 95, 14
      expect(log(s)).to eq(['beforeinput 5 insertText 6', 'input 6', 'change 6'])
      # (…with nothing to step to, nothing)
      press s, 95, 14
      expect(log(s)).to eq([])
      press s, 95, 21
      expect(log(s)).to eq(['beforeinput 6 insertText 5', 'input 5', 'change 5'])
      press s, 50, 14
      press s, 95, 3
      expect(log(s)).to eq([])
    end

    # (…as it is let go: Chrome, and HTML's "the change event would only fire when the user let go of the knob". Firefox
    # has it at the press)
    it 'says change once the button is up' do
      s = session_of(spin)
      s.execute_script("for (const t of ['mousedown', 'mouseup', 'click']) f.addEventListener(t, () => L.push(t))")
      press s, 95, 14
      expect(log(s)).to eq(['mousedown', 'beforeinput 5 insertText 6', 'input 6', 'mouseup', 'change 6', 'click'])
    end

    it 'is at the other end of a right-to-left field' do
      s = session_of(spin.sub('id=f', 'id=f dir=rtl'))
      press s, 95, 14
      press s, 8, 14
      expect(s.evaluate_script('f.value')).to eq('6')
    end

    it 'does nothing where the press or its beforeinput is canceled, or no user edits the field', :aggregate_failures do
      ['f.onbeforeinput = (e) => e.preventDefault()', 'f.onmousedown = (e) => e.preventDefault()', 'f.readOnly = true', 'f.disabled = true', 'f.style.appearance = "textfield"'].each do |script|
        s = session_of(spin)
        s.execute_script(script)
        press s, 95, 14
        expect(s.evaluate_script('f.value')).to eq('5'), script
        expect(log(s).grep(/^(input|change)/)).to eq([]), script
      end
    end
  end

  describe 'a range' do
    it 'is moved by the keys along it, by a tenth, and to its ends', :aggregate_failures do
      value = ->(attrs, key) { after_keys("type=range #{attrs}", key) }
      keys = %i[right up left down page_up page_down home end]
      expect(keys.map {|key| value.('value=50', key) }).to eq(%w[51 51 49 49 60 40 0 100])
      expect(keys.map {|key| value.('min=0 max=10 step=3 value=3', key) }).to eq(%w[6 6 0 0 6 0 0 9])
      expect(%i[right left up].map {|key| value.('value=50 dir=rtl', key) }).to eq(%w[49 51 51])
      # (Chrome: a hundredth of it; Firefox 1)
      expect(value.('min=0 max=1 step=any value=0.5', :right)).to eq('0.51')
    end

    it 'says input and change where it moves' do
      s = session_of('<input id=f type=range value=99>')
      s.find('#f').send_keys(:right, :right, :end)
      expect(log(s)).to eq(['input 100', 'change 100'])
    end

    it 'takes the arrows for itself with a list of suggestions' do
      expect(after_keys('type=range value=50 list=l><datalist id=l><option>10</datalist', :down)).to eq('49')
      expect(after_keys('type=date value=2026-03-15 list=l><datalist id=l><option>2020-01-01</datalist', :down)).to eq('2026-02-15')
    end

    # (…7 less 66 steps of 0.1; and HTML has a value past a maximum below the minimum stay at the minimum)
    it 'has a value on its steps as they are written, and its minimum where that is past its maximum' do
      s = session_of('<input id=f type=range value=7 step=0.1 max=30><input id=e type=range value=7 max=-10 step=300>')
      expect(s.evaluate_script('[(f.value = 0.4, f.value), e.value]')).to eq(%w[0.4 0])
    end
  end
end
