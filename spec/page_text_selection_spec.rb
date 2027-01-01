# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/engine_global'
require_relative 'support/session_teardown'

# The page's own text selected with the pointer (pointer.rs `place_caret`) — a press places the caret, a drag, a second
# press or Shift selects — and what a selection reads as (rendered.rs `Reading::Selection`). Every figure Chrome's and
# Firefox's (real input, 2026-12-24).
RSpec.describe 'selecting the text of a page', :engine_global do
  html = <<~HTML
    <!DOCTYPE html><meta charset=utf-8>
    <style>body { margin: 0; font: 16px/20px monospace } p { margin: 0 } #no { user-select: none }</style>
    <p id=one>alpha <b>bold</b> beta</p><p id=two>gamma delta</p><p id=no>nothing</p>
    <p><button id=button>press</button> <a id=link href="#x">link</a></p>
    <div id=ed contenteditable><span id=e1>first</span><br><span id=e2>second</span></div>
    <table id=table><tr><th id=h1>H1</th><th>H2</th></tr><tr><td id=c1>one a</td><td id=c2>two</td><td>three</td></tr></table>
    <p id=lines>up<br><span id=down>down</span></p><p id=beside style="padding-right: 200px; width: 100px"><a href="#y" id=only>only</a></p>
    <p><span id=before>be</span><img alt>fore</p><p id=over>base<span style="position: absolute">abs</span></p>
    <textarea id=area>typed text</textarea><div inert id=inert>inert</div>
    <script>
      window.S = getSelection();
      // The pointer pressed, moved with the button held and released, at the starts and ends of elements.
      const point = ([el, side]) => { const r = el.getBoundingClientRect(); return [side ? r.right - 1 : r.left + 1, r.top + r.height / 2]; };
      const drag = (from, ...to) => {
        const s = RustyRacer.steps, act = (phase, [x, y]) => s.pointerAction(phase, s.pointerTargetAt(null, x, y), x, y, 0, {});
        act(1, point(from)); act(2, point(from));
        for (const place of to) act(1, point(place));
        act(4, point(to.at(-1) || from));
      };
    </script>
  HTML
  let(:session) { simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|s| s.visit '/' } }

  def js(script) = session.execute_script(script)
  def value(script) = session.evaluate_script(script)

  describe 'by the pointer' do
    it 'places the caret at a press, dropping what was selected' do
      js 'S.selectAllChildren(one)'
      session.find('#two').click
      expect(value('[S.isCollapsed, S.anchorNode.data]')).to eq([true, 'gamma delta'])
    end

    it 'keeps the selection at a press on a control' do
      js 'S.selectAllChildren(one)'
      session.find('#button').click
      expect(value('S.toString()')).to eq('alpha bold beta')
    end

    it 'selects what a drag passes over' do
      js 'drag([one, false], [two, false], [one.querySelector("b"), true])'
      expect(value('S.toString()')).to eq('alpha bold')
    end

    it 'selects no further once a script has focused a field' do
      js <<~JS
        const point = (el) => { const r = el.getBoundingClientRect(); return [r.left + 1, r.top + 5]; };
        const act = (phase, [x, y]) => RustyRacer.steps.pointerAction(phase, RustyRacer.steps.pointerTargetAt(null, x, y), x, y, 0, {});
        act(1, point(one)); act(2, point(one)); area.focus(); act(1, point(two)); act(4, point(two));
      JS
      expect(value('[S.toString(), document.activeElement.id]')).to eq(['', 'area'])
    end

    it 'selects the word a double click is on' do
      session.find('b').double_click
      expect(value('S.toString()')).to eq('bold')
    end

    it 'selects no further than the cell or the line a double click is in' do
      %w[c2 down before].each do |id|
        session.find("##{id}").double_click
        expect(value('S.toString()')).to eq(session.find("##{id}").text)
      end
    end

    it 'places the caret in the link beside the press, and selects what a drag passes over in one' do
      js 'drag([beside, 1])'
      expect(value('[S.anchorNode === only.firstChild, S.anchorOffset]')).to eq([true, 4])
      js 'drag([two, 0], [link, 1])'
      expect(value('S.toString()')).to eq("gamma delta\n\npress link")
    end

    it 'extends the selection with Shift held' do
      js 'S.collapse(one.firstChild, 2)'
      session.find('#two').click(:shift)
      expect(value('[S.anchorNode.data, S.anchorOffset, S.focusNode.data]')).to eq(['alpha ', 2, 'gamma delta'])
    end

    it 'asks the page first, by selectstart, which it can refuse' do
      js "S.selectAllChildren(two); document.addEventListener('selectstart', (e) => { window.started = e.target.nodeName; e.preventDefault(); })"
      js 'drag([one, false], [one.querySelector("b"), true])'
      expect(value('[started, S.toString()]')).to eq(['#text', 'gamma delta'])
    end

    it 'extends nothing with Shift into an editing host it focuses, or out of one' do
      session.find('#e2').click(:shift)
      expect(value('[document.activeElement.id, S.anchorNode.data, S.isCollapsed]')).to eq(['ed', 'second', true])
      js 'S.selectAllChildren(e1)'
      session.find('#two').click(:shift)
      expect(value('S.toString()')).to eq('first')
    end

    it 'extends a selection made backwards from its anchor, in its editing host' do
      js 'ed.focus(); S.setBaseAndExtent(e2.firstChild, 4, one.firstChild, 3)'
      session.find('#e1').click(:shift)
      expect(value('[S.anchorNode.data, S.anchorOffset, S.focusNode.data]')).to eq(['second', 4, 'first'])
    end

    it 'asks before Shift extends a caret to a selection' do
      js "S.collapse(one.firstChild, 2); addEventListener('selectstart', (e) => { S.said = e.target.id || e.target.nodeName; e.preventDefault() })"
      session.find('#two').click(:shift)
      expect(value('[S.said, S.isCollapsed]')).to eq(['#text', true])
    end

    it 'places the caret at a press of another button' do
      session.find('#two').right_click
      expect(value('S.anchorNode.data')).to eq('gamma delta')
    end

    it 'places an editing host\'s caret at a press of any button' do
      js 'ed.focus(); S.collapse(e1.firstChild, 1)'
      session.find('#e2').right_click
      expect(value('S.anchorNode.data')).to eq('second')
    end

    it 'keeps what is selected in an editing host for a context menu asked for on it' do
      js 'ed.focus(); S.selectAllChildren(e2); ed.oncontextmenu = () => { ed.dataset.seen = S.toString() }'
      session.find('#e2').right_click
      expect(value('[ed.dataset.seen, S.toString()]')).to eq(%w[second second])
    end
  end

  describe 'read as text' do
    it 'is the rendered text, without what no user selects' do
      js 'S.setBaseAndExtent(one, 0, link, 1)'
      expect(value('S.toString()')).to eq("alpha bold beta\n\ngamma delta\n\npress link")
    end

    it 'separates the cells and the rows it holds, and no out-of-flow box' do
      js 'S.setBaseAndExtent(h1.firstChild, 0, c1.firstChild, 5)'
      expect(value('S.toString()')).to eq("H1\tH2\none a")
      js 'S.selectAllChildren(over)'
      expect(value('S.toString()')).to eq('baseabs')
    end

    it 'is the selected text of the focused text control' do
      js 'S.selectAllChildren(one); area.focus(); area.setSelectionRange(0, 5)'
      expect(value('S.toString()')).to eq('typed')
    end

    it 'leaves out what is inert' do
      js 'S.selectAllChildren(inert)'
      expect(value('S.toString()')).to eq('')
    end

    def selected(html)
      value("(over.innerHTML = #{html.to_json}, S.selectAllChildren(over), S.toString())")
    end

    # Chrome 159 and Firefox 162 alike, but where it says otherwise (2026-12-27). An `innerText` has both line feeds.
    it 'makes one line feed of a line break and the end of the block it ends' do
      {
        'a<br><div>b</div>'                                      => "a\nb",
        '<div>a<br></div>b'                                      => "a\nb",
        '<div>a<br> <i></i></div>b'                              => "a\nb",
        '<div>a<br><br></div>b'                                  => "a\n\nb",
        'a<div><br></div>b'                                      => "a\n\nb",
        '<ul><li>a<br><li>b</ul>'                                => "a\nb",
        "<pre>a\n\n</pre>c"                                      => "a\n\nc",
        "<div style='white-space:pre'>a\n<div>b</div></div>"     => "a\nb",
        # (…Chrome ends a table with one more line feed)
        '<table><tr><td>a<br></td></tr><tr><td>b</td></tr></table>' => "a\nb"
      }.each do |html, text|
        expect(selected(html)).to eq(text), html
      end
      expect(value("(over.innerHTML = '<div>a<br></div>b', over.innerText)")).to eq("a\n\nb")
    end

    it 'counts the line breaks there among those a paragraph asks for' do
      {
        '<div>a<br><br></div><p>b</p>'          => "a\n\nb",
        'a<br><br><br><p>b</p>'                 => "a\n\n\nb",
        "<pre>a\n\n\n</pre><p>b</p>"            => "a\n\n\nb",
        '<div><div>a</div><br></div><p>b</p>'   => "a\n\nb",
        '<div>a</div><p><br></p><div>b</div>'   => "a\n\n\nb"
      }.each do |html, text|
        expect(selected(html)).to eq(text), html
      end
    end

    # From the start of the text `b` to that of the text `c`, as a triple click has it, or from the end of `b` through `c`.
    it 'has the line breaks before the block it ends at the start of' do
      from = lambda {|html, start, to|
        value(<<~JS)
          (() => {
            over.innerHTML = #{html.to_json};
            const texts = document.createTreeWalker(over, NodeFilter.SHOW_TEXT), at = {};
            while (texts.nextNode()) at[texts.currentNode.data.trim()] = texts.currentNode;
            const c = at.c.data.indexOf('c');
            S.setBaseAndExtent(at.b, #{start}, at.c, c + #{to});
            return S.toString();
          })()
        JS
      }
      {
        '<div>b</div><div>c</div>'                              => "b\n",
        "<div>b</div>\n<div>\n c</div>"                         => "b\n",
        '<p>b</p><p>c</p>'                                      => "b\n\n",
        '<ul><li>b<li>c</ul>'                                   => "b\n",
        '<table><tr><td>b<tr><td>c</table>'                     => "b\n",
        '<table><thead><tr><td>b</thead><tr><td>c</table>'      => "b\n",
        '<div>b</div><div style="visibility:hidden">c</div>'    => "b\n",
        '<div>b</div><div style="user-select:none">c</div>'     => "b\n",
        'b <i>c</i>'                                            => 'b '
      }.each do |html, text|
        expect(from.(html, 0, 0)).to eq(text), html
      end
      expect(from.("<div>b</div>\n<div>c</div>", 1, 1)).to eq("\nc")
      expect(from.('b <i>c</i>', 1, 1)).to eq(' c')
      # (…to where the block itself starts, and to no further than the blocks before it)
      expect(value("(over.innerHTML = '<p>b</p><p>c</p>', S.setBaseAndExtent(over, 0, over.lastChild, 0), S.toString())")).to eq("b\n\n")
      expect(selected("<p>b</p>\n")).to eq('b')
    end

    # …and no breaks where nothing that shows is on their other side (`|` where the selection starts, `^` where it ends)
    it 'has the breaks at an end of the selection only between two lines that show' do
      {
        '<div>|x</div>^<div></div>'                                            => 'x',
        '<div>|x</div>^<div hidden>h</div>'                                    => 'x',
        '<div>|x</div>^<div style="visibility:hidden">n</div>'                 => 'x',
        '<div>|x</div>^<div style="user-select:none">n</div>'                  => 'x',
        "<div>|x</div>\n^<div>y</div>"                                         => "x\n",
        "<div>|x</div>\n^<div><img></div>"                                     => "x\n",
        "<div>|x</div>\n^<input>"                                              => "x\n",
        "<div>|x</div>\n^<progress></progress>"                                => "x\n",
        '<div>|x</div><div>^<br></div>'                                        => "x\n",
        '<div><b>x|</b></div>^f'                                               => '',
        '<b>x|</b>^<br>f'                                                      => '',
        'y|<span><div>z^</div></span>'                                         => 'z',
        'x|<i> <div>z^</div></i>'                                              => "\nz",
        '<div style="visibility:hidden">x|</div><div>y^</div>'                 => 'y',
        "<div>x<span style='visibility:hidden'>n|</span></div>\n<div>y^</div>" => "\ny",
        '<table><tr><td>| </td></tr><tr><td>y^</td></tr></table>'              => "\ny",
        '<table><tr><td>|x</td></tr><tr><td> ^</td></tr></table>'              => "x\n",
        '<table><tr><td>|x</td></tr><tr><td><b> ^</b></td></tr></table>'       => "x\n",
        '<ul><li>|x</li><li>^</li></ul>'                                       => "x\n",
        '<ul><li>| <li>y^</ul>'                                                => "\ny",
        # (…a blank block with a line after it)
        '<div>|x</div><div>^</div><div>y</div>'                                => "x\n",
        '<p>|x</p><p>^</p><p>y</p>'                                            => "x\n\n",
        '<div>|x</div><div><b> </b>^</div><div>y</div>'                       => "x\n",
        '<div>|x</div><div>^</div><div><img></div>'                            => "x\n",
        '<div>|x</div><div><img><i>^</i></div><div>y</div>'                    => "x\n",
        "<div>|x</div><div style='visibility:hidden'>n^n</div><div>y</div>"    => "x\n",
        # (…white space beside what is hidden, amid a line)
        '<div>|x <i hidden>n^</i>y</div>'                                      => 'x ',
        '<div>|x<i hidden>n^</i> y</div>'                                      => 'x',
        '<div>|x <i hidden>n^</i></div>'                                       => 'x',
        '<div>|x</div> <i hidden>n^</i><div>y</div>'                           => "x\n",
        '<div>x<i hidden>n|</i> y^</div>'                                      => ' y',
        "<div>|x <i style='visibility:hidden'>n^n</i> y</div>"                 => 'x ',
        "<div>x <i style='visibility:hidden'>n|n</i> y^</div>"                 => ' y',
        "<div>x <i style='visibility:hidden'>|n^</i> y</div>"                  => '',
        '<div>x <i hidden>|n^</i> y</div>'                                     => '',
        '<p>x |<i hidden>n^</i>y</p>'                                          => '',
        '<p hidden>x| ^n</p>y'                                                 => '',
        '<div>|x</div><span>^</span>y'                                         => "x\n",
        '<div>|x</div><div style="display: contents">^</div><div>y</div>'      => "x\n",
        '<div>|x</div><div>^</div><hr>'                                        => "x\n",
        "<div>|\uFFFF</div>\uFFFF\uFFFF<div>^y</div>"                          => "\uFFFF\n\uFFFF\uFFFF\n"
      }.each do |html, text|
        expect(value(<<~JS)).to eq(text), html
          (() => {
            over.innerHTML = #{html.to_json};
            const texts = document.createTreeWalker(over, NodeFilter.SHOW_TEXT), ends = {};
            while (texts.nextNode()) {
              for (const mark of '|^') {
                const node = texts.currentNode, at = node.data.indexOf(mark);
                if (at < 0) continue;
                node.deleteData(at, 1);
                ends[mark] = [node, at];
              }
            }
            const point = ([node, at]) => {
              if (node.data) return [node, at];
              const parent = node.parentNode, index = [...parent.childNodes].indexOf(node);
              node.remove();
              return [parent, index];
            };
            const end = point(ends['^']);
            S.setBaseAndExtent(...point(ends['|']), ...end);
            return S.toString();
          })()
        JS
      end
    end

    it 'has the lines of what is hidden, and none of a float' do
      hidden = "style='visibility:hidden'"
      {
        "a<div #{hidden}>x</div>b"                                             => "a\nb",
        "a<br #{hidden}>b"                                                     => "a\nb",
        "a<span #{hidden}>x<br>y</span>b"                                      => "a\nb",
        "a<div #{hidden}>x<div style='visibility:visible'>v</div></div>b"      => "a\nv\nb",
        "a<span style='float:left'>b</span>c"                                  => 'abc',
        "<p style='display:inline'>a</p>b"                                     => 'ab',
        "a<br style='display:block'>b"                                         => "a\nb",
        "a<img style='display:block'>b"                                        => 'ab',
        "a<input style='display:block'>b"                                      => 'ab',
        "a<iframe style='display:block'></iframe>b"                            => 'ab'
      }.each do |html, text|
        expect(selected(html)).to eq(text), html
      end
    end

    # (…what no text goes after, too)
    it 'ends the line of a block with no text the selection ends with' do
      {
        'a<div style="height:5px"></div>'                                        => "a\n",
        '<span>a<div style="height:5px"></div></span>'                           => "a\n",
        "a<div><img style='width:5px;height:5px'></div>"                         => "a\n",
        'a<div><input type=checkbox></div>'                                      => "a\n",
        'a<div><select><option>x</select></div>'                                 => "a\n",
        "a<div style='display:flex'><img style='width:5px;height:5px'></div>"    => "a\n",
        "a<img style='display:block'>"                                           => 'a',
        'a<div style="height:5px"></div>b'                                       => "a\nb",
        'a<div style="user-select:none">x</div>'                                 => 'a',
        'a<div style="user-select:none; height: 5px"></div>b'                    => 'ab',
        'a<hr style="user-select:none">b'                                        => 'ab',
        'a<div inert></div>b'                                                    => 'ab',
        '<p>a</p><div style="user-select:none"></div><p>b</p>'                   => "a\n\nb",
        'a<div></div>b'                                                          => "a\nb",
        '<p>a</p><div style="user-select:none;height:5px"><p>x</p></div>'        => 'a'
      }.each do |html, text|
        expect(selected(html)).to eq(text), html
      end
    end

    # (…Chrome ends a table with one more line feed)
    it 'separates the cells that can be selected, and no row holding nothing' do
      {
        "<table><tr><td>a<td style='visibility:hidden'>x<td>b</table>"             => "a\t\tb",
        "<table><tr><td>a<td style='user-select:none'>x<td>b</table>"              => "a\tb",
        "<table><tr><td>a<td style='user-select:none'>x<tr><td>b</table>"          => "a\nb",
        "<table><tr><td>a<tr style='visibility:hidden'><td>x<tr><td>b</table>"     => "a\nb",
        '<table><tr><td>a<tr><td><tr><td>b</table>'                                => "a\nb"
      }.each do |html, text|
        expect(selected(html)).to eq(text), html
      end
    end
  end
end
