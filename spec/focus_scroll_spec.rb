# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# What brings an element into view: being focused — by Tab, a label, a script, a failed validation (HTML "focus()" and
# the sequential focus navigation's) — and being typed in or set by the driver (WebDriver "Element Send Keys": "scroll into
# view the element"). Each centres it in what scrolls it, as Chrome 159 and Firefox 162 centre what they focus; both leave
# one a WebDriver command scrolled first nearer the edge it came in at (measured 2026-12-24).
RSpec.describe 'an element focused or typed in out of view' do
  fields = <<~HTML
    <div style="height:3000px"></div>
    <input id=i value=ab required><textarea id=ta></textarea><input type=date id=dt><input type=range id=rg><input type=file id=fi>
    <div id=ce contenteditable>x</div><button id=b>b</button>
    <div style="height:3000px"></div>
  HTML
  head  = '<!doctype html><meta charset="utf-8"><style>body { margin: 0 }</style><label id=lb for=i>label</label><input id=first>'
  pages = {
    '/page'     => "#{head}#{fields}<input id=last>",
    '/scroller' => "#{head}<div id=s style=\"height:200px;overflow:auto\">#{fields}</div><div style=\"height:3000px\"></div><input id=last>"
  }

  let(:session) { simulated_session(->(env) { [200, {'content-type' => 'text/html;charset=utf-8'}, [pages[env['PATH_INFO']]]] }) }

  # Where the middle of element `id` is in what scrolls it — the viewport, or the scroller — 0 its top and 1 its bottom,
  # and how far each has scrolled.
  def place(id)
    session.evaluate_script(<<~JS)
      (() => {
        const box = document.getElementById(#{id.inspect}).getBoundingClientRect();
        const s = document.getElementById('s')?.getBoundingClientRect() ?? {top: 0, height: innerHeight};
        return Math.round((box.top + box.height / 2 - s.top) / s.height * 10) / 10;
      })()
    JS
  end

  def scrolled = session.evaluate_script('[scrollY, document.getElementById("s")?.scrollTop ?? 0].map((n) => n > 0)')

  ways = {
    'set'                     => ['i', ->(s) { s.find('#i').set('zz') }],
    'set of a date'           => ['dt', ->(s) { s.find('#dt').set('2020-01-02') }],
    'set of a range'          => ['rg', ->(s) { s.find('#rg').set('7') }],
    'set of an editing host'  => ['ce', ->(s) { s.find('#ce').set('q') }],
    'send_keys'               => ['ta', ->(s) { s.find('#ta').send_keys('q') }],
    'send_keys to a button'   => ['b', ->(s) { s.find('#b').send_keys('q') }],
    'Tab'                     => ['i', ->(s) { s.find('#first').send_keys(:tab) }],
    'Shift+Tab'               => ['b', ->(s) { s.find('#last').send_keys(%i[shift tab]) }],
    'a click on its label'    => ['i', ->(s) { s.find('#lb').click }],
    'reportValidity()'        => ['i', ->(s) { s.execute_script('const i = document.getElementById("i"); i.value = ""; i.reportValidity()') }],
    'focus()'                 => ['i', ->(s) { s.execute_script('document.getElementById("i").focus()') }],
    'send_keys once focused'  => [
      'i',
      lambda {|s|
        s.execute_script('document.getElementById("i").focus({preventScroll: true})')
        s.find('#i').send_keys('q')
      }
    ]
  }
  {'/page' => [true, false], '/scroller' => [false, true]}.each do |path, moved|
    ways.each do |name, (id, act)|
      it "is centred by #{name}, in the #{path.delete('/')}" do
        session.visit(path)
        act.call(session)
        expect([place(id), scrolled]).to eq([0.5, moved])
      end
    end

    # (…neither browser either, but Firefox's `insertText`)
    it "is left where it is by what focuses it with no scroll, or not at all, in the #{path.delete('/')}" do
      session.visit(path)
      session.execute_script('document.getElementById("i").focus({preventScroll: true})')
      session.execute_script('document.getElementById("i").select()')
      session.execute_script('document.execCommand("insertText", false, "zz")')
      session.find('#fi').set(__FILE__)
      expect(scrolled).to eq([false, false])
    end
  end

  # (…HTML "focus()": "If focusUpdated is true and options["preventScroll"] is false, then scroll a target into view")
  it 'is left where it is by a focus() that moves no focus: of the element focused already, or of one that takes none' do
    session.visit('/page')
    got = session.evaluate_script(<<~JS)
      (() => {
        const [i, b] = ['i', 'b'].map((id) => document.getElementById(id));
        b.disabled = true;
        i.focus();
        return [i, b, i.parentNode].map((el) => (scrollTo(0, 0), el.focus(), scrollY));
      })()
    JS
    expect(got).to eq([0, 0, 0])
  end

  it 'is shown again by a key where content above it grew since the last' do
    session.visit('/page')
    session.find('#i').send_keys('a')
    session.execute_script("document.body.style.overflowAnchor = 'none'; document.body.insertAdjacentHTML('afterbegin', '<div style=\"height:3000px\"></div>')")
    session.find('#i').send_keys('b')
    expect(place('i')).to eq(0.5)
  end

  it 'moves nothing that is in view' do
    session.visit('/page')
    session.execute_script('scrollTo(0, 2900)')
    session.find('#i').set('zz')
    session.find('#ta').send_keys(:tab)
    expect(session.evaluate_script('scrollY')).to eq(2900)
  end
end
