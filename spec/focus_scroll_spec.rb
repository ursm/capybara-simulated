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

  # (…HTML "focus()" centres it whether in view or not)
  it 'is left where it is by a focus() along an axis it is shown on: wholly down the page, in part across it' do
    session.visit('/page')
    got = session.evaluate_script(<<~JS)
      (() => {
        document.body.innerHTML = '<div style="height:3000px;width:3000px"></div><button id=a style="position:absolute;left:300px;top:300px;box-sizing:border-box;width:100px;height:40px;border:0">a</button>';
        const a = document.getElementById('a');
        const seen = [[0, 0], [0, 200], [250, 0], [350, 100], [300, 300], [0, 1000]].map(([x, y]) => {
          a.blur();
          scrollTo(x, y);
          a.focus();
          return [scrollX, scrollY];
        });
        document.documentElement.style.scrollPaddingTop = '100px';
        a.blur();
        scrollTo(0, 200);
        a.focus();
        const padded = scrollY;
        a.blur();
        scrollTo(0, 250);
        a.focus();
        return [seen, padded, scrollY !== 250];
      })()
    JS
    expect(got).to eq([[[0, 0], [0, 200], [250, 0], [350, 100], [300, 300], [0, 0]], 200, true])
  end

  # (…a textarea longer than the box around it covers that box, and its caret is still to be shown. The figures are Chrome
  # 159's, which centres the caret; Firefox 162 shows it by the least move, at 121 and 171 for the second and the third.
  # With text selected Chrome moves nothing and Firefox shows the selection's focus)
  it "shows a textarea's caret by a focus(), in it and around it" do
    session.visit('/page')
    got = session.evaluate_script(<<~JS)
      (() => {
        document.body.innerHTML = '<div id=sc style="overflow:auto;height:200px;width:300px"><textarea id=t style="font:16px/20px monospace;box-sizing:border-box;border:0;padding:0;display:block;width:200px"></textarea><div style="height:900px"></div></div>';
        const t = document.getElementById('t'), sc = document.getElementById('sc');
        t.value = Array.from({length: 60}, (_, i) => 'line ' + (i + 10)).join('\\n');
        return [[1200, 0, 0], [1200, 0, 120], [150, 0, 120], [150, 600, 120]].map(([height, before, at]) => {
          t.blur();
          t.style.height = height + 'px';
          t.style.marginTop = before + 'px';
          t.setSelectionRange(at, at);
          sc.scrollTop = t.scrollTop = 0;
          t.focus();
          return [sc.scrollTop, t.scrollTop];
        });
      })()
    JS
    expect(got).to eq([[0, 0], [210, 0], [0, 235], [575, 235]])
  end

  # (…and one it is no longer than centred itself, wherever its caret is in it: Firefox 162's figures and the text's.
  # Chrome 159 centres the caret, at 918 and 508)
  it 'centres a textarea out of view, not its caret' do
    session.visit('/page')
    got = session.evaluate_script(<<~JS)
      [['top:1000px;left:0', 'line\\n'.repeat(20)], ['top:0;left:600px', 'line\\n'.repeat(20)], ['top:0;left:600px', '']].map(([at, value]) => {
        document.body.innerHTML = `<div id=c style="overflow:auto;width:200px;height:200px;position:relative"><textarea id=x style="position:absolute;${at};width:150px;height:60px;box-sizing:border-box"></textarea><div style="width:2000px;height:2000px"></div></div>`;
        const c = document.getElementById('c'), x = document.getElementById('x');
        x.value = value;
        x.setSelectionRange(0, 0);
        x.focus();
        return [c.scrollTop, c.scrollLeft];
      })
    JS
    expect(got).to eq([[930, 0], [0, 575], [0, 575]])
  end

  # (…nothing of a document in a frame that is not rendered is: Chrome 159 and Firefox 162, 2026-12-25)
  it 'focuses and scrolls nothing in a `display: none` frame' do
    session.visit('/page')
    got = session.evaluate_script(<<~JS)
      ['display: none', ''].map((style) => {
        document.body.innerHTML = `<div style="${style}"><iframe></iframe></div>`;
        const { contentWindow: w, contentDocument: d } = document.querySelector('iframe');
        d.body.innerHTML = '<div style="height: 2000px"></div><textarea id=t>abc</textarea><div style="height: 2000px"></div>';
        const t = d.getElementById('t'), seen = [];
        t.focus();
        seen.push(d.activeElement === t, w.scrollY > 0);
        w.scrollTo(0, 0);
        t.scrollIntoView();
        seen.push(w.scrollY > 0);
        w.scrollTo(0, 500);
        return [...seen, w.scrollY];
      })
    JS
    expect(got).to eq([[false, false, false, 0], [true, true, true, 500]])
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
