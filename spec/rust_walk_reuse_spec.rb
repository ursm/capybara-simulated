# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'
require_relative 'support/engine_global'

# The Rust walk's pass puts back the layout of every subtree it built exactly as the last pass did
# (`walk_reuse.rs`): each element's subtree is a chunk of the measure cache, keeping its id for as long as its records,
# runs, grid values and inline entries are the same, positions made its own. A geometry read cannot tell a put-back
# layout from a fresh one, so these count the put-backs — and hold the geometry against a page laid out afresh.
RSpec.describe 'the Rust walk puts back what did not change', engine_global: true do
  around do |example|
    saved = ENV['CSIM_NL_REUSE_VERIFY']
    ENV['CSIM_NL_REUSE_VERIFY'] = nil
    example.run
  ensure
    ENV['CSIM_NL_REUSE_VERIFY'] = saved
  end

  def session(body)
    html = "<!DOCTYPE html><html><head><style>body { margin: 0 } .r { padding: 2px } </style></head><body>#{body}</body></html>"
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    s
  end

  ROWS = (1..60).map {|i| %(<div class="r"><p><span id="s#{i}">row #{i}</span> <b>x</b></p></div>) }.join

  # Every row an edit did not touch is put back; the edited one, and the ancestors whose subtree it is in, are not.
  it 'puts back the rows an edit did not touch' do
    s = session(%(<div id="top">top</div><div id="l">#{ROWS}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 'top', 's4', 'top']) edit(id);
        const [p0] = __dom.layoutMeasureCounts(), passes = RustyRacer.steps.nativeLayoutStats().rust;
        edit('s5');
        return [__dom.layoutMeasureCounts()[0] - p0, RustyRacer.steps.nativeLayoutStats().rust - passes];
      })()
    JS
    expect(got[1]).to eq(1)                  # …laid out by the Rust walk's pass, or the count says nothing
    expect(got[0]).to be >= 55
  end

  # …each row nested deep as well: a measure taken inside one being kept is not kept itself (layout.rs
  # `MEASURED_ROWS_PER_PASS_ROW`), so the cache holds each row's records once, not once per level it is nested
  # in — which outgrew its cap, and left most rows with no measure to put back, laid out again on every pass.
  it 'puts back the rows of a list nested deep that an edit did not touch' do
    nested = (1..60).map {|i| "#{'<div>' * 10}<div class=\"r\"><span id=\"s#{i}\">row #{i}</span></div>#{'</div>' * 10}" }.join
    s = session(%(<div id="top">top</div><div id="l">#{nested}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 'top', 's4', 'top']) edit(id);
        const [p0, , , , , l0] = __dom.layoutMeasureCounts();
        edit('s5');
        const [p1, , , , , l1] = __dom.layoutMeasureCounts();
        return [p1 - p0, l1 - l0];
      })()
    JS
    expect(got[0]).to be >= 55
    expect(got[1]).to be < 150                # …the edited row's spine and the rows' roots, not every row's nest
  end

  # …and a row that leaves its floats in the context around it (a clearfix row) is put back whole, the floats it left
  # with it (layout.rs `Measured::left`) — each row among the floats of the rows above it, which end above it: met by
  # nothing in it (`floats_met`), they key no measure of it. (A box counts as laid out where its measure is put back,
  # too: the difference is what was laid out afresh.)
  it 'puts back a clearfix row an edit did not touch' do
    nest = '<div><div><div><p>a</p><p>b</p></div></div></div>'
    rows = (1..60).map {|i| %(<div class="r"><div style="float:left;width:40%">#{nest}<span id="s#{i}">row #{i}</span></div><div style="float:left;width:40%">#{nest}</div><div style="clear:both"></div></div>) }.join
    s = session(%(<div id="top">top</div><div id="l">#{rows}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 'top', 's4', 'top']) edit(id);
        const [p0, , , , , l0] = __dom.layoutMeasureCounts();
        edit('s5');
        const [p1, , , , , l1] = __dom.layoutMeasureCounts();
        return [p1 - p0, l1 - l0];
      })()
    JS
    expect(got[0]).to be >= 2 * 58           # …each row, as a box beside the floats and as one asked for its margins alone
    expect(got[1] - got[0]).to be < 50       # …the edited row and its spine
  end

  # …and so is a box laid out beside a float of its formatting context — a page's content beside its sidebar — where
  # the floats it meets are where they were around it (`Measured::floats`).
  it 'puts back the rows beside a float an edit did not touch' do
    s = session(%(<div style="float:right;width:30%;height:5000px">sidebar</div><div id="top">top</div><div id="l">#{ROWS}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 's40', 's4', 's40']) edit(id);
        const [p0, , , , , l0] = __dom.layoutMeasureCounts();
        edit('s5');
        const [p1, , , , , l1] = __dom.layoutMeasureCounts();
        return [p1 - p0, l1 - l0];
      })()
    JS
    expect(got[1] - got[0]).to be < 30
  end

  # …and where an edit grows a row, every row below it moves among the floats of the rows above: met by nothing in them
  # still, those floats key none of their measures — not even through a negative margin in a float of theirs, which is a
  # context of its own (`reaches_up`). And beside a float they DO meet, rows that move are laid out with nothing kept
  # around the chunks in them, which keep measures of their own (`moved_floats`) — until the floats stay where they went.
  {
    'the clearfix rows below a row that grows' => [
      ->(nest) { (1..60).map {|i| %(<div class="r"><div style="float:left;width:40%">#{nest}<span id="s#{i}">row #{i}</span></div><div style="float:left;width:40%">#{nest}</div><div style="clear:both"></div></div>) }.join },
      %(<div><div><div style="margin-bottom:-1px"><p>a</p><p>b</p></div></div></div>),
      150
    ],
    'the rows beside a float below a row that grows' => [
      ->(nest) { %(<div style="float:right;width:30%;height:5000px">sidebar</div>) + (1..60).map {|i| %(<div class="r"><span id="s#{i}">row #{i}</span>#{nest}</div>) }.join },
      %(<div style="display:flex"><div><div><p>a</p><p>b</p></div></div><div><p>c</p></div></div>),
      240
    ]
  }.each do |what, (page, nest, most)|
    it "puts back what it can of #{what}" do
      s = session(%(<div id="l">#{page.(nest)}</div>))
      got = s.evaluate_script(<<~JS)
        (() => {
          const grow = () => { document.getElementById('s5').innerHTML += '<br>x'; document.body.offsetHeight; };
          document.body.offsetHeight;
          for (let k = 0; k < 3; k++) grow();
          const [p0, , , , , l0] = __dom.layoutMeasureCounts();
          grow();
          const [p1, , , , , l1] = __dom.layoutMeasureCounts();
          return l1 - l0 - (p1 - p0);
        })()
      JS
      expect(got).to be < most
    end
  end

  it 'puts back a block beside a float again once it has moved' do
    inner = (1..20).map {|i| "<div><div><p>p#{i}</p></div></div>" }.join
    s = session(%(<div style="width:400px"><div style="float:left;width:100px;height:3000px"></div><div id="top">top</div><div id="b">#{inner}</div><div id="u">u</div></div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = () => { document.getElementById('u').firstChild.data += 'u'; document.body.offsetHeight; };
        document.body.offsetHeight;
        document.getElementById('top').innerHTML += '<br>x';
        for (let k = 0; k < 3; k++) edit();
        const l0 = __dom.layoutMeasureCounts()[5];
        edit();
        return __dom.layoutMeasureCounts()[5] - l0;
      })()
    JS
    # (…laid out, not laid out less put back: the block laid out with the chunks in it put back is the regression)
    expect(got).to be < 20
  end

  # …and one pass meets a block beside floats twice where its container is not first in its flow: among the container's
  # own floats in the container's probe, and among its context's too where the container is placed. Each finds its own
  # measure, and neither throws away the other's as one among floats that have moved.
  it 'puts back a block its container probes among fewer floats than it is placed among' do
    inner = (1..20).map {|i| "<div><div><p>p#{i}</p></div></div>" }.join
    s = session(%(<div style="width:400px"><div style="float:left;width:100px;height:3000px"></div><div>top</div><div><div style="float:right;width:50px;height:3000px"></div><div id="u">u</div><div>#{inner}</div></div></div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = () => { document.getElementById('u').firstChild.data += 'u'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (let k = 0; k < 3; k++) edit();
        const [, k0, , , , l0] = __dom.layoutMeasureCounts();
        edit();
        const [, k1, , , , l1] = __dom.layoutMeasureCounts();
        return [k1 - k0, l1 - l0];
      })()
    JS
    # (…54 laid out: the probe's measure of the block put back, the block laid out where it is placed, the rows in it put
    # back; 154 at the base, which kept nothing among floats, and 192 when each threw the other's away)
    expect(got[0]).to eq(0)
    expect(got[1]).to be < 80
  end

  # …and where the text landed is read off the pass that laid it out (walk_ops.rs `lay_out`): a range's rects after an
  # edit ask no pass of their own, which put back no measure a pass reading only boxes had kept, as one held no text.
  it 'reads the text geometry off the pass a box read made' do
    s = session(%(<div id="top">top</div><div id="l">#{ROWS}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const range = document.createRange();
        const rects = () => { range.selectNodeContents(document.getElementById('s7')); return range.getClientRects()[0]; };
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 'top', 's4', 'top']) edit(id);
        const passes = RustyRacer.steps.nativeLayoutStats().rust;
        edit('s5');
        const rect = rects();
        return [RustyRacer.steps.nativeLayoutStats().rust - passes, rect.top === document.getElementById('s7').getBoundingClientRect().top];
      })()
    JS
    expect(got).to eq([1, true])
  end

  # …and what is put back is what laying it out again comes to, a stretched item's records included: the stretch is the
  # layout's own, not left in them (`height_from_outside`).
  it 'puts back a stretched item of a grid as it was' do
    ENV['CSIM_NL_REUSE_VERIFY'] = '1'
    s = session(<<~HTML)
      <style>div { min-height: 3px }</style>
      <div><div><div id="f"></div></div></div><div><div style="display:grid"><div style="display:flex">text</div></div></div>
    HTML
    expect(s.evaluate_script("(document.body.offsetHeight, f.style.float = 'left', document.body.offsetHeight)")).to eq(s.evaluate_script('document.body.offsetHeight'))
  end

  # …and so is what a pass keeps of a box it asks about more than once (`layout.rs`, "The answers of a pass"): laid out
  # afresh with nothing kept, the page is the same, before and after a change in it.
  it 'answers for a box as laying it out again does' do
    ENV['CSIM_NL_REUSE_VERIFY'] = '1'
    column = 'display:flex;flex-direction:column'
    shapes = [
      %(<div style="display:grid;grid-template-rows:minmax(20px,1fr) auto"><div></div><div style="#{column};min-height:40px"><p class="t">a</p><div style="min-height:50%"></div></div></div>),
      %(<div style="display:flex;height:150px"><div style="#{column};flex:1"><div class="t" style="flex:1"><div style="height:50%">a</div></div><div style="flex:1 1 auto;max-height:30px">b</div></div></div>),
      %(<div style="display:flex"><div style="display:grid;flex:1"><div style="height:100%"><div class="t" style="float:left;height:30px">a</div></div></div><div>b<br>c</div></div>),
      %(<table style="height:90px"><tr><td><div style="display:flex;height:100%"><div class="t">a</div></div><td>b<br>c</table>),
      %(<div><div style="float:left;height:30px">f</div><p>a</p><div style="display:flow-root"><p class="t">b</p></div><div style="clear:both">c</div></div>),
      %(<div style="display:flex;align-items:baseline"><div style="display:inline-grid;min-height:40px"><div class="t" style="aspect-ratio:2">a</div></div><div style="font-size:30px">b</div></div>),
      %(<div style="float:right;width:40px;height:60px">f</div><div><p>a a a a a a</p><div class="t">b b b b b b b</div><p>c c c c c c c</p></div>),
      %(<div><div style="float:left;width:30%"><p class="t">a</p></div><div style="float:left;width:30%">b</div><div style="clear:both"></div></div><p>after</p>)
    ]
    s = session(shapes.map {|shape| "<div>#{shape}</div>" }.join)
    got = s.evaluate_script(<<~JS)
      [...document.querySelectorAll('.t')].flatMap((t) => [
        ['fontSize', '24px'], ['minHeight', '50%'], ['display', 'flex'], ['height', '10px']
      ].map(([property, value]) => { t.style[property] = value; return document.body.offsetHeight; }))
    JS
    expect(got.size).to eq(shapes.size * 4)   # …each a pass that threw nothing
  end

  # …and not WALKED again either: a row whose flat subtree nothing changed in since the last pass (its stamp), whose
  # walk reads nothing outside it that moved, is spliced back from that pass — each of the rows but the edited one, two
  # records apiece.
  it 'splices back the rows an edit did not touch' do
    s = session(%(<div id="top">top</div><div id="l">#{ROWS}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 'top']) edit(id);
        const spliced = () => __dom.layoutMeasureCounts()[3];
        const n0 = spliced();
        edit('s5');
        return spliced() - n0;
      })()
    JS
    expect(got).to be >= 2 * 58
  end

  # …and so are the items of a flex container: an item is spliced back as a block child is (`Walk::child_box`), what its
  # container makes of it (its alignment, its basis) written anew over its record.
  it 'splices back the items of a flex container an edit did not touch' do
    items = (1..60).map {|i| %(<div class="r"><p><span id="s#{i}">item #{i}</span> <b>x</b></p></div>) }.join
    s = session(%(<div id="top">top</div><div id="l" style="display:flex;flex-direction:column">#{items}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 'top']) edit(id);
        const counts = () => __dom.layoutMeasureCounts();
        const [, , , s0, w0] = counts();
        edit('s5');
        const [, , , s1, w1] = counts();
        return [s1 - s0, w1 - w0];
      })()
    JS
    expect(got[0]).to be >= 2 * 58
    expect(got[1]).to be <= 12
  end

  # …and so are a grid's items, a table's cells, the floats of a block and the atomic inlines and floats on its lines — the
  # last in a block of lines beside a block child too, which is taken back where it makes no line (`Walk::rollback`):
  # each a child box of its container (`Part`), what its walk reads of the container as that kept beside its record. (A
  # table's rows are walked again, a record apiece.)
  {
    'the items of a grid' => ->(cells) { %(<div style="display:grid;grid-template-columns:1fr 1fr">#{cells.join}</div>) },
    'the cells of a table' => ->(cells) { %(<table>#{cells.each_slice(2).map {|row| "<tr>#{row.map {|c| "<td>#{c}</td>" }.join}</tr>" }.join}</table>) },
    'the floats of a block' => ->(cells) { cells.map {|c| %(<div style="float:left;width:40%">#{c}</div>) }.join },
    'the atomic inlines on its lines' => ->(cells) { %(<p>#{cells.map {|c| %(<span style="display:inline-block">#{c}</span>) }.join(' ')}</p>) },
    'the floats on its lines beside a block child' => ->(cells) { %(<div>#{cells.map {|c| %(<span style="float:left">#{c}</span>) }.join(' ')}<div>block</div></div>) }
  }.each do |what, page|
    it "splices back #{what} an edit did not touch" do
      walked = what.include?('table') ? 12 + 30 : 12
      cells = (1..60).map {|i| %(<div class="r"><p><span id="s#{i}">cell #{i}</span> <b>x</b></p></div>) }
      s = session(%(<div id="top">top</div><div id="l">#{page.(cells)}</div>))
      got = s.evaluate_script(<<~JS)
        (() => {
          const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
          document.body.offsetHeight;
          for (const id of ['s3', 'top']) edit(id);
          const counts = () => __dom.layoutMeasureCounts();
          const [, , , s0, w0] = counts();
          edit('s5');
          const [, , , s1, w1] = counts();
          return [s1 - s0, w1 - w0];
        })()
      JS
      expect(got[0]).to be >= 2 * 58
      expect(got[1]).to be <= walked
    end
  end

  # …and what a grid tells the items of its subgrids (CSS Grid 2 §9): a subgrid whose measure is put back has the tracks it
  # was handed with it, and a question — what the columns are sized by, how wide a vertical item makes one — leaves
  # nothing of its answer in a record it is asked of. Nor does an area written in a box by a grid outside of what is
  # put back.
  {
    'a baseline group in a nested subgrid'      => [%(<div style="display:inline-grid"><div style="grid-column:3;display:grid;grid-template-columns:subgrid [x] [y] [z]"><div style="display:grid;grid-template-columns:subgrid"><div id="b" style="grid-column:2;justify-self:baseline">a<br>b</div></div></div><div id="a">aa bb</div></div>), ["a.append('z')", "b.style.gap = '3px'"]],
    'a vertical item of a nested subgrid'       => [%(<div id="b">aa</div><div style="display:grid"><div style="display:grid;grid-template-columns:subgrid"><div style="display:inline-grid;grid-template-columns:subgrid"><div style="writing-mode:vertical-rl"></div>ab</div></div><div id="a"></div></div>), ["a.textContent = 'aaa'", "b.append('z')"]],
    'a vertical grid in one its ratio sizes'    => [%(<div style="display:grid"><div style="aspect-ratio:2;display:grid"><div style="writing-mode:vertical-rl;display:grid">aaaaaaaa</div></div></div><div id="a"></div>), ["a.append('z')"]],
    'items laid out at another subgrid size'    => [%(<div style="display:grid"><div style="direction:rtl;display:grid;grid-template-columns:subgrid"><div style="justify-self:baseline">a</div><div style="display:inline-grid;grid-template-columns:subgrid"><div style="justify-self:baseline"></div></div></div></div><div id="a"></div>), ["a.append('z')"]],
    'an area in a grid outside'                 => [%(<div style="display:grid;position:relative"><div style="display:grid;transform:scale(1);grid-template-columns:subgrid"><div style="writing-mode:vertical-lr">b<div style="position:absolute;grid-area:1/2;width:50%">c</div></div><div id="a">a</div></div></div>), ["a.style.width = '77px'", "a.parentNode.style.gap = '4px'"]],
    'an item of a subgrid with a percentage'    => [%(<div style="display:inline-grid"><div style="writing-mode:vertical-rl;display:grid"><div style="display:grid;grid-template-columns:subgrid;grid-column:span 2"><div style="width:50%;aspect-ratio:1">a b c d e f</div></div></div></div>), []],
    'an item of a subgrid with percent padding' => [%(<div style="font:16px/22px monospace;display:flex;writing-mode:vertical-rl"><div style="width:300px">x</div><div style="display:grid;grid-template-rows:20% auto;max-width:150px"><div style="display:grid;grid-template-columns:subgrid;grid-template-rows:subgrid"><div style="padding-left:4%;aspect-ratio:2">a b c d e f g h i j k l m</div></div></div></div>), []]
  }.each do |name, (body, edits)|
    it "puts back what a grid hands down: #{name}" do
      # (…held against one laid out afresh, and as it is without)
      [nil, '1'].each do |verify|
        ENV['CSIM_NL_REUSE_VERIFY'] = verify
        s = session(body)
        s.evaluate_script('document.body.offsetHeight')
        edits.each do |edit|
          s.execute_script(edit)
          expect { s.evaluate_script('document.body.offsetHeight') }.not_to raise_error
        end
      end
    end
  end

  # …and what is spliced back is what walking it again comes to: a floated table sizes itself only in a block's flow, not
  # on its lines (`self_sizes`), which a sibling moves it between; and an `inline-start` float reads its containing
  # block's direction, which a `display: contents` element between is not, and an anonymous cell's is its row's.
  it 'splices back a child box as walking it again does' do
    ENV['CSIM_NL_REUSE_VERIFY'] = '1'
    s = session(<<~HTML)
      <div style="width:300px"><table style="float:left;width:50%"><tr><td>x</td></tr></table><span id="t">text</span></div>
      <div style="width:300px"><div id="c" style="display:contents"><div style="float:inline-start;direction:ltr;width:50px">f</div></div>text</div>
      <table style="width:300px"><tr id="r"></tr></table>
    HTML
    # (…a float the parser would have put before the table: in a row, only a script puts it)
    s.execute_script "r.insertAdjacentHTML('beforeend', '<div style=\"float:inline-start;direction:ltr;width:50px\">f</div>')"
    expect(s.evaluate_script("(document.body.offsetHeight, t.remove(), c.style.direction = r.style.direction = 'rtl', document.body.offsetHeight)")).to eq(s.evaluate_script('document.body.offsetHeight'))
  end

  # …and a row REMOVED is a change to the list, not to the rows after it: each moves up a place in its parent's children,
  # which the arena keeps an index of — rewritten as a change of each row, every row after the removed one was walked
  # again rather than spliced back. Taking one from the middle of the list or adding one before it walks the list, its
  # ancestors and nothing of the rows.
  it 'splices back the rows after one removed from the list, and those after one inserted before them' do
    s = session(%(<div id="top">top</div><div id="l">#{ROWS}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const walked = (change) => {
          document.body.offsetHeight;
          const w0 = __dom.layoutMeasureCounts()[4];
          change();
          document.body.offsetHeight;
          return __dom.layoutMeasureCounts()[4] - w0;
        };
        const row = (id) => document.getElementById(id).parentNode.parentNode;
        return [walked(() => row('s30').remove()), walked(() => row('s5').before(document.createElement('div')))];
      })()
    JS
    expect(got[0]).to be <= 4
    expect(got[1]).to be <= 5
  end

  # …and a box inserted before the list moves every row's records, which is no change to any row: each keeps its chunk
  # through the insertion — and is measured afresh there only because it now stands elsewhere in its formatting context
  # (a measure is keyed on that) — so the next edit in the list puts every other row back. (A row that lost its chunk
  # would be new there, and not kept until the pass after.)
  it 'puts back the rows of a list something was inserted before' do
    s = session(%(<div id="top">top</div><div id="l">#{ROWS}</div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const edit = (id) => { document.getElementById(id).firstChild.data += '!'; document.body.offsetHeight; };
        document.body.offsetHeight;
        for (const id of ['s3', 'top', 's4', 'top']) edit(id);
        // (…put back, and how many measures the pass had to keep afresh: a row put back whole keeps none, where a row
        // measured again keeps its own — and puts back its paragraph, which counts the same as the row would)
        const delta = (edit_id) => {
          const [p0, k0] = __dom.layoutMeasureCounts();
          edit(edit_id);
          const [p1, k1] = __dom.layoutMeasureCounts();
          return [p1 - p0, k1 - k0];
        };
        document.getElementById('top').after(document.createElement('hr'));
        document.body.offsetHeight;
        const hr = delta('s6');
        // …a GRID too, which puts values in the grid stream every later record's key must not depend on (a record that
        // is no grid's or table's names no place in it)
        const t = document.createElement('div');
        t.style.cssText = 'display: grid; grid-template-columns: 1fr 2fr';
        t.innerHTML = '<i>a</i><i>b</i>';
        document.getElementById('top').after(t);
        document.body.offsetHeight;
        return [hr, delta('s7')];
      })()
    JS
    expect(got.map(&:first).min).to be >= 55
    expect(got.map(&:last).max).to be <= 10                  # …the rows' own measures, not their paragraphs'
  end

  # A web font arriving through `document.fonts` changes no node and no style — what it moves is the face generation —
  # so a subtree nothing else changed in would be spliced back with its text measured in the fallback face: a pass under
  # another generation splices nothing from the last. (Ahem: every glyph 1em, 20 glyphs at 16px.)
  it 'measures an untouched subtree in a web font that arrives through document.fonts' do
    ahem = File.binread(File.expand_path('wpt/fonts/Ahem.ttf', __dir__))
    html = <<~HTML
      <!DOCTYPE html><html><body style="margin:0;font:16px/20px sans-serif">
      <div><div><span id="s" style="font-family: 'Webby', serif">mmmmmmmmmm iiiiiiiii</span></div></div>
      <div id="other">o</div></body></html>
    HTML
    s = simulated_session(->(env) { env['PATH_INFO'] == '/f.ttf' ? [200, {'content-type' => 'font/ttf'}, [ahem]] : [200, {'content-type' => 'text/html'}, [html]] })
    s.visit '/'
    got = s.evaluate_async_script(<<~JS)
      const done = arguments[0];
      const warm = () => { for (let i = 0; i < 3; i++) { document.getElementById('other').firstChild.data += '!'; document.body.offsetHeight; } };
      document.body.offsetHeight; warm();
      const f = new FontFace('Webby', 'url(/f.ttf)');
      document.fonts.add(f);
      f.load().then(() => { warm(); done(document.getElementById('s').getBoundingClientRect().width); });
    JS
    expect(got).to eq(320)
  end

  # A record names its comparison functions by their offset in the realm's math table, and the offset has to name the
  # same program from pass to pass: a table built afresh per pass put `min(50%, 150px)` where `min(50%, 120px)` had
  # been, the record looked unchanged, and the width measured for the one was put back for the other (Chrome: 100,
  # 120, 100, 120, 150; the put-back said 120 three times over).
  it 'measures a box again when only the constants of its min() moved' do
    s = session(%(<div style="width:400px"><div id="r"><div id="b" style="width:min(50%, 100px)">b</div><span>t</span></div></div>))
    got = s.evaluate_script(<<~JS)
      (() => {
        const b = document.getElementById('b'), w = () => b.getBoundingClientRect().width;
        const out = [w()];
        for (const v of ['min(50%, 120px)', 'min(50%, 100px)', 'min(50%, 120px)', 'min(50%, 150px)']) { b.style.width = v; out.push(w()); }
        return out;
      })()
    JS
    expect(got).to eq([100, 120, 100, 120, 150])
  end

  # What is put back is what laying it out afresh gives: every row's box after a run of edits, against a page that
  # starts from where the edits left it.
  it 'lays out as a fresh page would' do
    script = <<~JS
      (() => {
        const edit = (id, t) => { document.getElementById(id).firstChild.data = t; document.body.offsetHeight; };
        document.body.offsetHeight;
        edit('s3', 'a much longer row three, long enough to wrap in a narrow box '.repeat(3));
        edit('top', 'top!');
        edit('s3', 'short');
        edit('s9', 'nine '.repeat(40));
        document.getElementById('l').style.width = '300px';
        document.body.offsetHeight;
        edit('s10', 'ten');
        return [...document.querySelectorAll('span, p, .r')].map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].join(','); });
      })()
    JS
    edited = session(%(<div id="top">top</div><div id="l">#{ROWS}</div>)).evaluate_script(script)
    fresh = session(%(<div id="top">top</div><div id="l">#{ROWS}</div>))
    fresh.execute_script('RustyRacer.steps.verifyLayoutReuse(true)')
    expect(fresh.evaluate_script(script)).to eq(edited)
  end

  # …and so does what is put back of a list item, a `<details>` or a skipped box whose only run is the engine's own, after a
  # text written before it is gone, or is another (the runs it names begin where the text's did).
  it 'puts back a run of its own where the runs before it moved' do
    [
      ['<div id=a>some text here</div><details>x</details><p id=p>a</p>', 'a.remove()'],
      ['<div id=a>some text here</div><details>x</details><p id=p>a</p>', 'a.hidden=true'],
      ['<div id=a>some text here</div><details open>x</details><p id=p>a</p>', "a.style.display='none'"],
      ['<div id=a>some text here</div><details><summary>s</summary>x</details><p id=p>a</p>', 'a.remove()'],
      ['<div id=a>some text here</div><ul><li></li></ul><p id=p>a</p>', 'a.remove()'],
      ['<div id=a>some text here</div><ul><li></li><li>x</li></ul><p id=p>a</p>', "a.textContent=''"],
      ['<div id=a>some text here</div><div contenteditable></div><p id=p>a</p>', 'a.remove()'],
      ['<div id=a>some text here</div><div><div contenteditable></div></div>', 'a.remove()'],
      ['<div id=a>some text here</div><div style="content-visibility:hidden">zz</div><p id=p>a</p>', 'a.remove()'],
      ['<div id=a>some text here</div><details><p>x</p></details>', 'a.remove()'],
      ['<div id=a>some text here</div><section><details><p>x</p></details></section><button id=b>go</button>', 'a.remove()'],
      ['<div id=a>some text <b>here</b> <i>more</i></div><section><details><p>x</p></details></section><button id=b>go</button>', "a.style.display='none'"],
      ['<div id=a>some text here</div><section><details open><p>x</p></details></section><button id=b>go</button>', "a.prepend('zz')"],
      ['<div id=a>x</div><section><details><p>x</p></details></section><button id=b>go</button>', "a.innerHTML='<b>lots</b> <i>of</i> <u>runs</u>'"],
      # …and a child of a box that lays its own out as items, or no longer does
      ['<details open id=a>tt <p></p></details>', "a.style.display='grid'"],
      ['<details open id=a>tt <p></p></details>', "a.style.display='flex'"],
      ['<details id=a open><p></p></details>', "a.style.display='grid'"],
      ['<div style="content-visibility:hidden" id=a><div>tt <p></p><p></p></div></div>', "a.style.display='grid'"],
      ['<div style="display:flex;height:60px" id=a><p></p><summary>late</summary>tail</div>', "a.style.contentVisibility='hidden';document.body.offsetHeight;a.style.display='contents'"]
    ].each do |body, change|
      s = session(body)
      s.execute_script('RustyRacer.steps.verifyLayoutReuse(true)')
      got, fresh = s.evaluate_script(<<~JS)
        (() => {
          const html = document.documentElement;
          const boxes = () => [...document.body.querySelectorAll('*')].map((e) => { const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].join(','); });
          boxes();
          (() => { #{change} })();
          const got = boxes();
          html.style.display = 'none';
          document.body.offsetHeight;
          html.style.display = '';
          return [got, boxes()];
        })()
      JS
      expect(got).to eq(fresh), "#{body} after #{change}"
    end
  end

  # What is put back of an inline box broken around a block, once the inline boxes before it are others, is its rect as
  # laying it out again gives it: the run of blocks in it is a fragment of it, found by its place among the pass's inline
  # boxes — on the page, and in a `<foreignObject>`.
  it 'puts back an inline box broken around a block where the inline boxes before it moved' do
    broken = '<div style="height:100px"><span id=s><div>x</div></span></div>'
    [
      ["<div><div id=u><p>x</p></div></div>#{broken}<br id=br>", "u.style.display = 'inline'"],
      ["<div><div id=u><p>x</p></div></div><svg width=300 height=100 style=\"display:block\"><foreignObject width=200 height=50>#{broken}</foreignObject></svg><br id=br>", "u.style.display = 'inline'"]
    ].each do |body, change|
      s = session(body)
      got, fresh = s.evaluate_script(<<~JS)
        (() => {
          const boxes = () => [...document.body.querySelectorAll('*')].map((e) => { const r = e.getBoundingClientRect(); return [e.localName, r.x, r.y, r.width, r.height].join(','); });
          boxes();
          br.remove();
          boxes();
          #{change};
          const got = boxes();
          document.body.replaceWith(document.body.cloneNode(true));
          return [got, boxes()];
        })()
      JS
      expect(got).to eq(fresh), "#{body} after #{change}"
    end
  end

  # …nor is a box of a `writing-mode` of its own spliced back where its parent's is another now: orthogonal to it, it is
  # sized the other way round (a vertical-rl button is as tall as its text is long in a horizontal line, too).
  it 'walks a box again whose parent changed its writing mode' do
    vertical = 'writing-mode:vertical-rl'
    [
      %(<button id=t style="#{vertical}">long text</button>),
      %(<span id=t style="display:inline-block;#{vertical}">long text</span>),
      %(<div id=t style="#{vertical}">long text</div>),
      %(<input id=t style="#{vertical}">)
    ].product([[vertical, ''], ['', vertical]]).each do |box, (was, now)|
      s = session(%(<div id=outer style="#{was}"><div>a #{box}</div></div>))
      got, fresh = s.evaluate_script(<<~JS)
        (() => {
          const rect = () => { const r = t.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; };
          rect();
          outer.style.cssText = '#{now}';
          const got = rect();
          document.documentElement.style.display = 'none';
          document.body.offsetHeight;
          document.documentElement.style.display = '';
          return [got, rect()];
        })()
      JS
      expect(got).to eq(fresh), "#{box} in #{was.inspect}, then #{now.inspect}"
    end
  end

  # …nor is a subtree put back whose absolute or fixed box, placed against the viewport, has an ancestor outside it that
  # contains it now — or one that did and no longer does (Chrome's and Firefox's figures of `#m`).
  it 'places an out-of-flow box against the containing block it has now' do
    body = <<~HTML
      <div style="height:30px"></div>
      <div id=outer style="margin-left:40px;width:200px"><div id=mid><div><i id=m style="position:%s;top:5px;right:10px;width:20px;height:20px"></i>text</div></div></div>
    HTML
    contained = [210, 35]
    viewport  = [994, 5]
    [
      ['absolute', 'outer.style.position = "relative"', contained],
      ['absolute', 'outer.style.transform = "translate(0)"', contained],
      ['absolute', 'mid.style.position = "relative"', contained],
      ['absolute', 'outer.style.filter = "blur(1px)"', contained],
      ['absolute', 'outer.style.contain = "layout"', contained],
      ['absolute', 'outer.style.willChange = "transform"', contained],
      ['absolute', 'outer.style.color = "red"', viewport],
      ['absolute', 'outer.style.position = "relative"; m.getBoundingClientRect(); outer.style.position = ""', viewport],
      ['fixed', 'outer.style.position = "relative"', viewport],
      ['fixed', 'outer.style.transform = "translate(0)"', contained],
      ['fixed', 'outer.style.transform = "translate(0)"; m.getBoundingClientRect(); outer.style.transform = ""', viewport]
    ].each do |position, change, at|
      got = session(format(body, position)).evaluate_script(<<~JS)
        (() => {
          const at = () => { const r = m.getBoundingClientRect(); return [r.x, r.y]; };
          at();
          #{change};
          return at();
        })()
      JS
      expect([position, change, got]).to eq([position, change, at])
    end
  end

  # What moves nothing a walk reads leaves the last pass standing (walk_reuse.rs `WalkReuse::stands`): an attribute of the
  # page's own, a class or a hover no rule names. `write` against a page laid out: the passes the read after it took, and
  # whether `#t`'s box moved — to where a page written so before it was first laid out has it.
  def passes_of(body, write, prepare: '')
    read = 'const r = document.getElementById("t").getBoundingClientRect(); return [r.x, r.y, r.width, r.height]'
    s    = session(body)
    s.execute_script(prepare)
    first, *passes, after = s.evaluate_script(<<~JS)
      (() => {
        const read = () => { #{read} };
        const first = read(), before = RustyRacer.steps.nativeLayoutStats().rust;
        #{write}
        const after = read();
        return [first, before, RustyRacer.steps.nativeLayoutStats().rust, after];
      })()
    JS
    fresh = session(body)
    fresh.execute_script("#{prepare}\n#{write}")
    expect(after).to eq(fresh.evaluate_script("(() => { #{read} })()"))
    [passes[1] - passes[0], after != first]
  end

  STANDING = {
    'a class no rule names'        => 't.className = "inert"',
    'a class that restyles no box' => 't.className = "red"',
    'a data attribute'             => 't.dataset.controller = "x"',
    'an ARIA attribute'            => 't.setAttribute("aria-expanded", "true"); t.removeAttribute("aria-expanded")',
    'a title'                      => 't.title = "x"',
    'a style that moves no box'    => 't.style.color = "red"',
    'a focus, and such a class'    => 'k.focus(); t.className = "red"'
  }.freeze
  STANDING.each do |what, write|
    it "lays nothing out for #{what}" do
      expect(passes_of(%(<style>.red, #k:focus { color: red }</style><button id="k">k</button><div id="t">text</div>), write)).to eq([0, false])
    end
  end

  it 'lays an image button out for its title, which it is labelled by' do
    expect(passes_of('<input type="image" id="t">', 't.title = "a long label of it"')).to match([be > 0, true])
  end

  it 'lays nothing out for a class of a control no rule names' do
    expect(passes_of('<input id="t" placeholder="abc">', 't.className = "inert"')).to eq([0, false])
  end

  # …nor a control's, or an element's above it, that only paints its placeholder, its file button or its contents otherwise:
  # the walk laid those out in styles of their own.
  PAINTED = {
    'a colour of a control'                => ['<style>.w { border-color: red; color: red }</style><input id="t" placeholder="abc">', 't.className = "w"'],
    'a colour above a control'             => ['<style>.w { color: red }</style><div id="p"><input id="t" placeholder="abc"></div>', 'p.className = "w"'],
    'a colour of a placeholder'            => ['<style>.w::placeholder { color: red }</style><textarea id="t" placeholder="abc"></textarea>', 't.className = "w"'],
    'a colour above a file button'         => ['<style>.w { color: red }</style><div id="p"><input id="t" type="file"></div>', 'p.className = "w"'],
    'a colour of a disclosure'             => ['<style>#p { display: flex } .w { color: red }</style><details id="p" open><summary>s</summary><div id="t">text</div></details>', 'p.className = "w"'],
    'the frames of a transition of colour' => ['<style>#t { border: 1px solid; transition: border-color 1s } #t:focus { border-color: red }</style><input id="t" placeholder="abc">', <<~JS]
      t.focus();
      getComputedStyle(t).borderColor;
      for (const a of t.getAnimations()) { a.pause(); for (const at of [200, 400, 600]) { a.currentTime = at; t.getBoundingClientRect(); } }
    JS
  }.freeze
  PAINTED.each do |what, (body, write)|
    it "lays nothing out for #{what}" do
      expect(passes_of(body, write)).to eq([0, false])
    end
  end

  # …whatever became of its placeholder while it showed none, no walk reading it.
  it 'lays nothing out for a colour of a control whose placeholder moved unseen' do
    body = '<style>#t:focus::placeholder { font-size: 9px } .w { color: red }</style><input id="t" placeholder="abc">'
    expect(passes_of(body, 't.className = "w"', prepare: <<~JS)).to eq([0, false])
      t.focus();
      t.getBoundingClientRect();
      t.value = 'x';
      t.getBoundingClientRect();
      t.blur();
      t.getBoundingClientRect();
      t.style.color = 'blue';
    JS
  end

  # …and what a box does read lays the page out again, the ways it reads it beside the element's own style among them.
  MOVING = {
    'a class a rule sizes'                 => ['<style>.w { width: 50px }</style><div id="t">text</div>', 't.className = "w"'],
    'a class a sibling is sized by'        => ['<style>.w + div { width: 50px }</style><p id="p"></p><div id="t">text</div>', 'p.className = "w"'],
    'a class an ancestor is sized by'      => ['<style>section:has(.w) { width: 50px }</style><section><p id="p"></p><div id="t">text</div></section>', 'p.className = "w"'],
    'an attribute generated text reads'    => ['<style>#t { float: left } #t::before { content: attr(data-x) }</style><div id="t" data-x="a">text</div>', 't.dataset.x = "a longer one"'],
    'a class that gives a box its text'    => ['<style>#t { float: left } .w::after { content: "after" }</style><div id="t">text</div>', 't.className = "w"'],
    'a class that numbers a counter'       => ['<style>#t { float: left } .w { counter-increment: n 1000 } #t::before { content: counter(n) }</style><p id="p"></p><div id="t">text</div>', 'p.className = "w"'],
    'a class that turns a marker'          => ['<style>.w::marker { content: "a long marker " }</style><ul style="float:left;list-style-position:inside" id="t"><li id="p">text</li></ul>', 'p.className = "w"'],
    'a class that sets a custom property'  => ['<style>#t { width: var(--w, 9px) } .w { --w: 50px }</style><div id="p"><div id="t">text</div></div>', 'p.className = "w"'],
    'a class that transforms a box'        => ['<style>.w { transform: translateX(50px) }</style><div id="t">text</div>', 't.className = "w"'],
    'a class of a shadow host'             => ['<div id="p"><div id="t">text</div></div>', 'p.className = "w"', 'p.attachShadow({mode: "open"}).innerHTML = "<style>:host(.w) { width: 50px }</style><slot></slot>"'],
    'a class that sizes a placeholder'     => ['<style>.w::placeholder { font-size: 40px }</style><input id="t" placeholder="abc" style="field-sizing:content">', 't.className = "w"'],
    'a class above that sizes one'         => ['<style>.w ::placeholder { font-size: 40px }</style><div id="p"><input id="t" placeholder="abc" style="field-sizing:content"></div>', 'p.className = "w"'],
    'a container that sizes one'           => ['<style>#p { container-type: inline-size; width: 200px } ::placeholder { font-size: 10cqw }</style><div id="p"><input id="t" placeholder="abc" style="field-sizing:content"></div>', 'p.style.width = "300px"'],
    'a class that sizes a file button'     => ['<style>.w::file-selector-button { font-size: 40px }</style><input id="t" type="file">', 't.className = "w"'],
    'a class that unboxes its contents'    => ['<style>#p { display: flex } .w::details-content { display: contents }</style><details id="p" open><summary>s</summary><p>above</p><div id="t">text</div></details>', 'p.className = "w"'],
    'an animation of a placeholder'        => ['<input id="t" placeholder="abc" style="field-sizing:content">', 'const a = t.animate({ fontSize: ["40px", "40px"] }, { duration: 1000, pseudoElement: "::placeholder" }); a.pause(); a.currentTime = 500'],
    'a focus a rule sizes'                 => ['<style>#t:focus { width: 50px }</style><button id="t">text</button>', 't.focus()'],
    'an attribute that sizes a control'    => ['<input id="t" size="10">', 't.setAttribute("size", "20")']
  }.freeze
  MOVING.each do |what, (body, write, prepare)|
    it "lays the page out for #{what}" do
      expect(passes_of(body, write, prepare: prepare.to_s)).to match([be_positive, true])
    end
  end

  # An inline fieldset is laid out as the lines break it, no box of its own, and is transformed as one all the same (Chrome:
  # 63.83 wide of 51.99): on a page that transforms nothing else, too.
  it 'transforms an inline fieldset alone on its page' do
    page = ->(more) { session(%(<fieldset id="t" style="display:inline;rotate:30deg">text</fieldset>#{more})) }
    read = '(() => { const r = document.getElementById("t").getBoundingClientRect(); return [r.x, r.y, r.width, r.height, document.getElementById("t").offsetWidth]; })()'
    got  = page.call('').evaluate_script(read)
    expect(got).to eq(page.call('<p style="translate:0 1px">z</p>').evaluate_script(read))
    expect(got[2]).to be > got[4]
  end

  # What a hit test reads of a box's style the walk read for it (walk.rs `Traits`): a class that changes it alone.
  it 'hits by the order and the skipping of a class' do
    s = session(<<~HTML)
      <style>
        #f { display: grid } #f > div { grid-area: 1 / 1; height: 20px } .late { order: 1 }
        #c { height: 20px } .skip { content-visibility: hidden }
      </style>
      <div id="f"><div id="a">a</div><div id="b">b</div></div><div id="c"><div id="d">d</div></div>
    HTML
    got = s.evaluate_script(<<~JS)
      (() => {
        const hits = () => [document.elementFromPoint(2, 5).id, document.elementFromPoint(2, 25).id];
        const out = [hits()];
        a.className = 'late'; c.className = 'skip'; out.push(hits());
        a.className = ''; c.className = ''; out.push(hits());
        return out;
      })()
    JS
    expect(got).to eq([%w[b d], %w[a c], %w[b d]])
  end
end
