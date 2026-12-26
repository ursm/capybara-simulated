# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# `text-transform` changes the case the layout measures and paints a run in (CSS Text 3 §2.1), character by character
# where the mapping keeps a character's length — the runs and the DOM's offsets stay one to one, so `ß` is laid out as it
# is where Chrome lays out `SS` — `capitalize` the first letter of each word, a word starting after anything but a
# letter, a digit, an apostrophe or a low line, across an inline box's edge. Each transformed span is as wide as the
# span written in the case it lays out (Chrome: 94.70 = 94.70, 67.97 = 67.97, 180.19 for `Hello World (Fine) Foo-Bar`,
# `Don't`, `3rd`, `X_y`).
RSpec.describe 'text-transform in layout' do
  let(:page) {
    <<~HTML
      <!doctype html><meta charset="utf-8"><body style="margin:0;font:16px serif">
      <div><span id=u style="text-transform:uppercase">upper case</span> <span id=U>UPPER CASE</span></div>
      <div><span id=l style="text-transform:lowercase">LOWER Case</span> <span id=L>lower case</span></div>
      <div><span id=c style="text-transform:capitalize">hello wor<b>ld</b> (fine) foo-bar don't 3rd x_y</span>
        <span id=C>Hello Wor<b>ld</b> (Fine) Foo-Bar Don't 3rd X_y</span></div>
      <div><span id=s style="text-transform:uppercase">straße</span> <span id=S>STRAßE</span></div>
    HTML
  }

  it 'lays a transformed run out in the case it renders' do
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    widths = session.evaluate_script(<<~JS)
      Object.fromEntries(['u', 'U', 'l', 'L', 'c', 'C', 's', 'S'].map((id) => [id, document.getElementById(id).getBoundingClientRect().width]))
    JS
    expect([widths['u'], widths['l'], widths['c'], widths['s']]).to eq([widths['U'], widths['L'], widths['C'], widths['S']])
    expect(session.evaluate_script("document.getElementById('c').innerText")).to eq("Hello World (Fine) Foo-Bar Don't 3rd X_y")
  end

  # A word starts at a line break, a block, a cell and an atomic inline, and after each (Chrome and Firefox, in the layout and
  # `innerText` both); a float is no part of the text around it (Firefox: Chrome's ends a word).
  it 'starts a word where the rendered text breaks' do
    page = <<~HTML
      <!doctype html><meta charset="utf-8"><body style="margin:0;font:16px serif;text-transform:capitalize">
      <ul id=ul><li>foo</li><li>bar</li></ul>
      <table id=t><tr><td>foo</td><td>bar</td></tr></table>
      <div id=br><span>foo<br>bar</span></div>
      <div id=p><p>foo</p><p>bar</p></div>
      <div id=img><span>foo</span><img alt="" style="width:5px"><span id=after>bar</span></div>
      <div id=ib>foo<span style="display:inline-block">x</span><span id=after-ib>bar</span></div>
      <div id=empty-ib>foo<span style="display:inline-block"></span>&shy;bar</div>
      <div id=block><div>foo</div>bar</div>
      <div id=video>foo<video></video>bar</div>
      <div id=float>foo<span style="float:left">.</span>bar</div>
      <div style="text-transform:none"><span id=bar>Bar</span></div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    texts = session.evaluate_script("['ul', 't', 'br', 'p', 'img', 'ib', 'empty-ib', 'block', 'video', 'float'].map((id) => document.getElementById(id).innerText)")
    expect(texts).to eq(["Foo\nBar", "Foo\tBar", "Foo\nBar", "Foo\n\nBar", 'FooBar', 'FooXBar', "Foo\u00ADBar", "Foo\nBar", 'FooBar', "Foo\n.\nbar"])
    widths = session.evaluate_script("['after', 'after-ib', 'bar'].map((id) => document.getElementById(id).getBoundingClientRect().width)")
    expect(widths.first(2)).to eq([widths[2]] * 2)
  end

  # A soft hyphen or another format control, a mark, an apostrophe, a low line and a middle dot leave a word as it is (UAX #29; Chrome and Firefox — but at
  # an inline box's edge, where a soft hyphen ends one in Chrome).
  it 'goes on with a word past what does not show' do
    words = ["ab\u00ADnd", "ab\u0301nd", "ab\u00B7nd", "ab\u2060nd", "ab\u00AD<b>nd</b>", "\u00ADnd", 'ab-nd', "'nd", 'ab _nd', "ab'nd"]
    shown = ["Ab\u00ADnd", "Ab\u0301nd", "Ab\u00B7nd", "Ab\u2060nd", "Ab\u00AD<b>nd</b>", "\u00ADNd", 'Ab-Nd', "'Nd", 'Ab _Nd', "Ab'nd"]
    svg   = ->(text) { %(<svg><text>#{text}</text></svg>) }
    page  = <<~HTML
      <!doctype html><meta charset="utf-8"><body style="margin:0;font:16px serif">
      <div id=words style="text-transform:capitalize">#{words.map {|w| "<p><span>#{w}</span></p>" }.join}#{svg.("ab\u00ADnd")}</div>
      <div id=shown>#{shown.map {|w| "<p><span>#{w}</span></p>" }.join}#{svg.("Ab\u00ADnd")}</div>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    widths, wanted = %w[words shown].map {|id| session.evaluate_script("[...document.querySelectorAll('##{id} :is(span, text)')].map((e) => e.getBoundingClientRect().width)") }
    expect(widths).to eq(wanted)
    expect(session.evaluate_script("[...document.querySelectorAll('#words span')].map((e) => e.innerText)")).to eq(shown.map {|w| w.gsub(/<.*?>/, '') })
  end

  # `capitalize` puts the first letter or digit of a word in title case, which is not always its uppercase: a digraph has a form of its
  # own, a ligature and `ß` one capital, a Georgian letter none (Chrome 159 and Firefox 162 alike). A circled letter is no letter
  # to it (CSS Text 3's typographic letter unit; Firefox, where Chrome has `Ⓐbc`), but is one to `uppercase` (both).
  it 'writes the first letter of a word in title case' do
    words = {
      'ǆa' => 'ǅa', 'ßa' => 'Ssa', 'ﬁx' => 'Fix', 'ŉa' => 'ʼNa', 'ᾳa' => 'ᾼa', 'ᾲa' => "\u1FBA\u0345a", 'ჩა' => 'ჩა', "\u0940a" => "\u0940A",
      'ⓐbc' => 'ⓐBc', 'xⓐy' => 'Xⓐy', '²a' => '²a'
    }
    body = words.keys.map {|word| "<p style='text-transform:capitalize'>#{word}</p>" }.join
    page = "<!doctype html><meta charset=utf-8><body style='font:16px serif'>#{body}<p style='text-transform:uppercase'>ⓐß</p><span style='text-transform:capitalize'>ǆ</span><span>ǅ</span>"
    got, widths = with_simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [page]] }) do |session|
      session.visit '/'
      session.evaluate_script("[[...document.querySelectorAll('p')].map((p) => p.innerText), [...document.querySelectorAll('span')].map((e) => e.getBoundingClientRect().width)]")
    end
    expect(got).to eq([*words.values, 'ⒶSS'])
    expect(widths[0]).to eq(widths[1])
  end

  # `innerText` takes words as the layout does: what is hidden, generated or outside the element read is a part of them (Chrome and Firefox,
  # but that Chrome has a word start after a counter's number, and go on after a block `::before`).
  it 'reads a word on from text it does not read' do
    page = <<~HTML
      <!doctype html><meta charset="utf-8"><style>
        body { margin: 0; font: 16px serif; text-transform: capitalize; counter-reset: n 7 }
        .before::before { content: "ab" }
        .after::after { content: "-" }
        .count::before { content: counter(n) }
        .block::before { content: "ab"; display: block }
      </style>
      <p><i style="visibility:hidden">a</i>'xa</p>
      <p><i class=before>'xa</i></p>
      <p><i class=before>xa</i></p>
      <p>a<i class=after></i>xa</p>
      <p><i class=count>xa</i></p>
      <p><i class=block>xa</i></p>
      <p>a<b>xa</b></p>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    texts = session.evaluate_script("[...document.querySelectorAll('p')].map((p) => (p.querySelector('b') || p).innerText)")
    expect(texts).to eq(["'xa", "'xa", 'xa', 'AXa', 'xa', 'Xa', 'xa'])
  end
end

# `font-size: 0`: text that takes no room and makes no line taller (the white-space gap between inline-blocks gone).
# Chrome, each [x, y, width, height]: the div 26 tall, the span 0x0 at 20, the inline-blocks at 0 and 30, the `<p>` 0 tall.
RSpec.describe 'font-size: 0 in layout' do
  it 'lays its text out as nothing' do
    page = <<~HTML
      <!doctype html><meta charset="utf-8"><body style="margin:0"><div id=d style="font-size:0;width:400px"><span id=s>hello</span><span id=b style="display:inline-block;width:30px;height:20px;font-size:16px">x</span><span id=b2 style="display:inline-block;width:30px;height:20px"></span></div><p id=p style="font-size:0;margin:0">zero</p>
    HTML
    session = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [page]] })
    session.visit '/'
    got = session.evaluate_script(<<~JS)
      ['d', 's', 'b', 'b2', 'p'].map((id) => { const r = document.getElementById(id).getBoundingClientRect(); return [id, r.x, r.y, r.width, r.height]; })
    JS
    expect(got).to eq([['d', 0, 0, 400, 26], ['s', 0, 20, 0, 0], ['b', 0, 6, 30, 20], ['b2', 30, 0, 30, 20], ['p', 0, 26, 1024, 0]])
  end
end
