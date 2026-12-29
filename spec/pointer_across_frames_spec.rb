# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/every_host_local'

# The pointer into and out of the documents of frames, Chrome 159 and Firefox 162, their WebDriver's (2026-12-27): each
# document it comes into has its own `over` and `enter` events, each it leaves its `out` and `leave`, with no related target,
# the innermost first and before the document around it hears anything. (Chrome's order: Firefox has every pointer event of
# all of them ahead of the mouse's.) What a gesture on an `<iframe>` element does, it does to what its document has there.
RSpec.describe 'a pointer across frames', :every_host_local do
  types = %w[
    pointerover pointerenter pointerout pointerleave pointermove pointerdown pointerup
    mouseover mouseenter mouseout mouseleave mousemove mousedown mouseup click dblclick auxclick contextmenu dragstart
  ]
  let(:pages) {
    {
      '/'  => page('p', '<iframe id="f" src="/f" style="position: absolute; left: 100px; top: 50px; width: 200px; height: 100px; border: 10px solid"></iframe>' \
                        "#{box('b', 'left: 400px; top: 50px')}#{box('c', 'left: 400px; top: 250px')}"),
      '/f' => page('f', '<div id="a" style="position: absolute; inset: 0">a</div>')
    }
  }
  let(:session) { simulated_session(->(env) { [200, {'content-type' => 'text/html'}, [pages.fetch(env['PATH_INFO'])]] }) }

  before { session.visit '/' }

  def box(id, at) = "<div id=\"#{id}\" style=\"position: absolute; #{at}; width: 100px; height: 100px\">#{id}</div>"

  define_method(:page) do |name, body|
    <<~HTML
      <!doctype html><meta charset="utf-8"><style>body { margin: 0 }</style><script>
        if (top === window) { window.log = []; addEventListener('message', (e) => log.push(e.data)); }
        for (const type of #{types.to_json}) {
          addEventListener(type, (e) => {
            if (e.target.nodeType !== 1) return;
            const name = (el) => el.id || el.nodeName;
            const s = '#{name}:' + type + ':' + name(e.target) + (e.relatedTarget ? '<' + name(e.relatedTarget) : '') + (e.buttons ? '#' + e.buttons : '');
            top === window ? log.push(s) : top.log ? top.log.push(s) : 0;
          }, true);
        }
      </script>#{body}
    HTML
  end

  # What is logged as the block runs, its `enter` and `leave` events of the documents' `<html>` and `<body>` left out.
  def log_of
    session.execute_script('log.length = 0')
    yield
    session.evaluate_script('log').grep_v(/(?:enter|leave):(?:HTML|BODY)/)
  end

  enters = %w[
    p:pointerover:f p:pointerenter:f p:mouseover:f p:mouseenter:f
    f:pointerover:a f:pointerenter:a f:mouseover:a f:mouseenter:a
  ]
  moves  = %w[f:pointermove:a f:mousemove:a]
  leaves = %w[f:pointerout:a f:pointerleave:a f:mouseout:a f:mouseleave:a]
  to_b   = %w[
    p:pointerout:f<b p:pointerleave:f<b p:pointerover:b<f p:pointerenter:b<f
    p:mouseout:f<b p:mouseleave:f<b p:mouseover:b<f p:mouseenter:b<f p:pointermove:b p:mousemove:b
  ]

  it 'is in the frame, hovering its element, and leaves it' do
    expect(log_of { session.find('#f').hover }).to eq(enters + moves)
    hovered = '[f.matches(":hover"), f.contentDocument.getElementById("a").matches(":hover")]'
    expect(session.evaluate_script(hovered)).to eq([true, true])
    expect(log_of { session.find('#b').hover }).to eq(leaves + to_b)
    expect(session.evaluate_script(hovered)).to eq([false, false])
  end

  it "leaves it for the element's own border" do
    session.find('#f').hover
    expect(log_of { session.find('#f').click(x: 3, y: 3, offset: :top_left) }).to eq(
      [*leaves, *%w[p:pointermove:f p:mousemove:f p:pointerdown:f#1 p:mousedown:f#1 p:pointerup:f p:mouseup:f p:click:f]]
    )
  end

  it 'comes into the page first from within the frame, and leaves it from there' do
    expect(log_of { session.within_frame('f') { session.find('#a').hover } }).to eq(enters + moves)
    expect(log_of { session.find('#b').hover }).to eq(leaves + to_b)
  end

  it 'comes into and out of a frame in a frame' do
    pages['/f'] = page('f', '<iframe id="g" src="/g" style="border: 0; width: 200px; height: 100px"></iframe>')
    pages['/g'] = page('g', '<div id="a" style="position: absolute; inset: 0">a</div>')
    session.visit '/'
    inner = %w[g:pointerover:a g:pointerenter:a g:mouseover:a g:mouseenter:a g:pointermove:a g:mousemove:a]
    expect(log_of { session.find('#f').hover }).to eq(enters.map {|s| s.sub('f:pointerover:a', 'f:pointerover:g').sub(/\Af:(.*):a\z/, 'f:\1:g') } + inner)
    expect(log_of { session.find('#b').hover }).to eq(leaves.map {|s| s.sub('f:', 'g:') } + leaves.map {|s| s.sub(/a\z/, 'g') } + to_b)
  end

  it 'opens a context menu in it' do
    session.find('#f').hover
    expect(log_of { session.find('#f').right_click }).to eq(
      [*moves, *%w[f:pointerdown:a#2 f:mousedown:a#2 f:contextmenu:a#2 f:pointerup:a f:mouseup:a f:auxclick:a]]
    )
  end

  it 'double clicks in it' do
    expect(log_of { session.find('#f').double_click }.grep(/click/)).to eq(%w[f:click:a f:click:a f:dblclick:a])
  end

  # A press made in a frame's document keeps the pointer in it until its release, whatever is under it: outside the frame it is
  # on the document's element. (Of two moves or more, as a user's are: one alone jumps out of the frame in Chrome.)
  it 'stays in it, pressed there, until its release' do
    session.find('#f').hover
    out = log_of { session.find('#f').drag_to(session.find('#b')) }
    over = %w[
      f:pointerout:a<HTML#1 f:pointerleave:a<HTML#1 f:pointerover:HTML<a#1 f:mouseout:a<HTML#1 f:mouseleave:a<HTML#1 f:mouseover:HTML<a#1
    ]
    expect(out - moves.map {|s| "#{s}#1" } - moves).to eq(
      [*%w[f:pointerdown:a#1 f:mousedown:a#1], *over, *%w[f:pointermove:HTML#1 f:mousemove:HTML#1] * 2, *%w[f:pointerup:HTML f:mouseup:HTML f:click:HTML]]
    )
    expect(session.evaluate_script('[...document.querySelectorAll(":active"), ...f.contentDocument.querySelectorAll(":active")].length')).to eq(0)
    expect(log_of { session.find('#b').hover }).to include('f:pointerout:HTML', 'p:pointerover:b<f')
  end

  it 'goes into it, pressed in the page, with no click' do
    into = log_of { session.find('#b').drag_to(session.find('#f')) }
    expect(into.grep(/down|up|click/)).to eq(%w[p:pointerdown:b#1 p:mousedown:b#1 f:pointerup:a f:mouseup:a])
    expect(into).to include('p:pointerout:b<f#1', 'f:pointerover:a#1')
  end

  # …but captured (Pointer Events `setPointerCapture`), it stays with the element that has it.
  it 'stays with the element that captured it' do
    capture = '%s.onpointerdown = (e) => e.target.setPointerCapture(e.pointerId)'
    session.execute_script(format(capture, 'b'))
    out = log_of { session.find('#b').drag_to(session.find('#f')) }
    expect(out.grep(/up|click/)).to eq(%w[p:pointerup:b p:mouseup:b p:click:b])
    expect(out.grep(/\Af:.*#1/)).to be_empty
    session.execute_script(format(capture, 'f.contentDocument.getElementById("a")'))
    expect(log_of { session.find('#f').drag_to(session.find('#b')) }.grep(/up|click/)).to eq(%w[f:pointerup:a f:mouseup:a f:click:a])
  end

  it 'is released on the page where a listener of the press takes the frame away' do
    session.execute_script('f.contentWindow.onmousedown = () => f.remove()')
    expect(log_of { session.find('#f').click }.grep(/down|up|click/)).to eq(%w[f:pointerdown:a#1 f:mousedown:a#1 p:pointerup:HTML p:mouseup:HTML])
  end

  # …its element's capture gone with it.
  it 'is on the page again where the frame of the element that captured it is taken away, or navigates' do
    pages['/h'] = '<p>h</p>'
    ['frameElement.remove()', "location.href = '/h'"].each do |by|
      session.visit '/'
      session.execute_script("f.contentWindow.eval(`a.onpointerdown = (e) => { a.setPointerCapture(e.pointerId); #{by} }`)")
      expect(log_of { session.find('#f').drag_to(session.find('#b')) }.grep(/up:/)).to eq(%w[p:pointerup:b p:mouseup:b])
      session.execute_script('onmousemove = (e) => { window.buttons = e.buttons }')
      session.find('#c').hover
      expect(session.evaluate_script('buttons')).to eq(0)
    end
  end

  it 'opens the context menu on the page where a listener of the press takes the frame away' do
    session.execute_script('f.contentWindow.onmousedown = () => f.remove()')
    expect(log_of { session.find('#f').right_click }.grep(/menu/)).to eq(%w[p:contextmenu:HTML#2])
  end

  # …a drag being over what is in it, the `<iframe>` element hearing nothing (real input, 2026-12-29; over the element in the
  # browsers' WebDriver), and no element of another document a related target.
  it 'drops in it' do
    session.execute_script(<<~JS)
      b.draggable = true;
      b.style.left = f.style.borderWidth = 0;
      window.heard = [];
      for (const doc of [document, f.contentDocument]) {
        for (const type of ['dragenter', 'dragleave', 'dragover', 'drop', 'dragend'])
          doc.addEventListener(type, (e) => { heard.push(type + ':' + e.target.id + (e.relatedTarget ? '<' : '')); if (type === 'dragover') e.preventDefault(); });
      }
    JS
    session.find('#b').drag_to(session.find('#f'))
    expect(session.evaluate_script('heard').slice_when { |x, y| x != y }.map(&:first)).to eq(
      %w[dragenter:b dragover:b dragenter:a dragleave:b dragover:a drop:a dragend:b]
    )
  end

  it 'is in a frame of another origin' do
    pages['/'] = pages['/'].sub('src="/f"', 'src="http://other.example/f"')
    pages['/f'] = '<!doctype html><meta charset="utf-8"><script>for (const t of ["mouseover", "mouseout", "contextmenu"]) addEventListener(t, (e) => top.postMessage(t + ":" + e.target.id, "*"))</script>' \
                  '<div id="a" style="position: absolute; inset: 0">a</div>'
    session.visit '/'
    session.find('#f').right_click
    session.find('#b').hover
    expect(session.evaluate_script('log').grep(/\Am\w+:a|\Ac\w+:a/)).to eq(%w[mouseover:a contextmenu:a mouseout:a])
  end

  it 'is on what is there once a listener of the move takes the frame away' do
    pages['/f'] = '<script>onmouseover = () => frameElement.remove()</script><p>x</p>'
    session.visit '/'
    session.find('#f').right_click
    expect(session.evaluate_script('log').grep(/contextmenu/)).to eq(%w[p:contextmenu:HTML#2])
  end

  # A listener of the page's, as the pointer comes to the frame, that takes it away, hides it or moves it: a click of an element
  # in it is on what is there now (Chrome; Firefox too presses on the page, but where the frame is gone, no one).
  it 'clicks what is there once the page has taken the frame of its element from under it' do
    ['f.remove()', "f.style.display = 'none'", "f.style.left = '500px'"].each do |run|
      session.visit '/'
      session.execute_script("f.addEventListener('mouseenter', () => { #{run} }, {once: true})")
      expect(log_of { session.within_frame('f') { session.find('#a').click } }.grep(/down|up|click/)).to eq(
        %w[p:pointerdown:HTML#1 p:mousedown:HTML#1 p:pointerup:HTML p:mouseup:HTML p:click:HTML]
      ), run
    end
  end

  # …where a right click and a double click, WebDriver's actions, raise (Chrome, Firefox), nothing pressed — but of a frame that
  # moved, its element found where it is — and a hover, made by then, doesn't (Chrome, where Firefox raises).
  it 'refuses the actions of an element whose frame the page has taken from under it' do
    {
      'f.remove()'               => Capybara::Simulated::StaleElement,
      "f.style.display = 'none'" => Capybara::Simulated::ElementNotInteractable
    }.each do |run, error|
      %i[right_click double_click].each do |action|
        session.visit '/'
        session.execute_script("f.addEventListener('mouseenter', () => { #{run} }, {once: true})")
        out = log_of {
          session.within_frame('f') do
            a = session.find('#a').native
            expect { a.public_send(action) }.to raise_error(error), "#{action} #{run}"
          end
        }
        expect(out.grep(/down|up|click|menu/)).to be_empty, "#{action} #{run}"
      end
      session.visit '/'
      session.execute_script("f.addEventListener('mouseenter', () => { #{run} }, {once: true})")
      expect(log_of { session.within_frame('f') { session.find('#a').hover } }).to include('p:mouseenter:f'), run
    end
    # (…the first click of the two made, no error: Chrome, where Firefox raises)
    session.visit '/'
    session.execute_script('f.contentWindow.onclick = () => { f.style.display = "none" }')
    expect(log_of { session.within_frame('f') { session.find('#a').double_click } }.grep(/click/)).to eq(%w[f:click:a])
    session.visit '/'
    session.execute_script("f.addEventListener('mouseenter', () => { f.style.left = '500px' }, {once: true})")
    expect(log_of { session.within_frame('f') { session.find('#a').right_click } }.grep(/down|menu/)).to eq(
      %w[f:pointerdown:a#2 f:mousedown:a#2 f:contextmenu:a#2]
    )
  end
end
