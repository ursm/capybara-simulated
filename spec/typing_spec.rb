# frozen_string_literal: true

require 'capybara/simulated'
require 'rack'
require_relative 'support/session_teardown'

# The user typing into a text control (text_selection.rs `type_text`): at its selection, `maxlength` cutting it short,
# a number field refusing a keystroke that leaves no number being entered. Every expectation is Chrome's.
RSpec.describe 'typing into a text control' do
  it 'inserts at the selection, cut at maxlength, a number field keeping a number' do
    html = <<~HTML
      <!DOCTYPE html><input id=m maxlength=3><input id=n type=number><input id=s value=hello><textarea id=t maxlength=" 4x"></textarea>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.find(:css, '#m').send_keys('abcde')
    s.find(:css, '#n').send_keys('1e+1-')
    s.execute_script("const s = document.getElementById('s'); s.focus(); s.setSelectionRange(1, 3);")
    s.find(:css, '#s').send_keys('X')
    s.find(:css, '#t').send_keys('abcdef')
    expect(s.evaluate_script(<<~JS)).to eq(['abc', '1e+1', false, 'hXlo', 2, 'abcd'])
      (() => {
        const g = (id) => document.getElementById(id);
        return [g('m').value, g('n').value, g('n').validity.badInput, g('s').value, g('s').selectionStart, g('t').value];
      })()
    JS
  end

  # (…Chrome's; Firefox takes the text as bad input, its value '' too)
  it 'takes what is selected of a number field out as it refuses the text typed over it' do
    html = '<!DOCTYPE html><input id=n type=number value=12 oninput="log.push(value)"><script>log = []</script>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.execute_script('n.focus(); n.select()')
    s.send_keys 'x'
    expect(s.evaluate_script('[n.value, log]')).to eq(['', ['']])
    s.send_keys 'x'
    expect(s.evaluate_script('[n.value, log]')).to eq(['', ['']])
    s.send_keys '5'
    expect(s.evaluate_script('[n.value, log]')).to eq(['5', ['', '5']])
    # (…and of a text the characters it has no use of: Chrome's again)
    taken = ['1,234', '42 ', '$5', '1.5.2'].map {|text|
      s.evaluate_script("(n.select(), document.execCommand('insertText', false, '#{text}'), n.value)")
    }
    expect(taken).to eq(%w[1234 42 5 1.52])
  end

  # …and as much of what `set` gives it, Selenium's own with Chrome (with Firefox, and Cuprite, `1,234` is ''); a full-width digit,
  # `．` or `－` is its ASCII form in Chrome 159 and Firefox 162 (2027-01-01).
  it 'takes the same characters of a text set' do
    html = '<!DOCTYPE html><meta charset=utf-8><input id=n type=number>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    texts = {'1,234' => '1234', '$5' => '5', '1 000' => '1000', '１２' => '12', '－３．５' => '-3.5', '-3e2' => '-3e2', '1e' => '', 'abc' => ''}
    texts.each do |text, value|
      field = s.find(:css, '#n')
      field.set text
      expect([text, field.value]).to eq([text, value])
      s.execute_script("n.value = ''")
      field.send_keys text
      expect([text, field.value]).to eq([text, value])
    end
    expect(s.evaluate_script('n.validity.badInput')).to be false
  end

  # The editing keys: Backspace / Delete remove the selection or the character before / after the caret, a surrogate
  # pair one; the arrows collapse a selection to its start / end or step a character; Home / End go to the ends of the
  # caret's line in a textarea.
  it 'takes the editing keys as Chrome does' do
    html = "<!DOCTYPE html><meta charset=utf-8><input id=i value=hello><textarea id=t>ab\ncd</textarea>"
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    state = ->(id) { s.evaluate_script("(() => { const e = document.getElementById('#{id}'); return [e.value, e.selectionStart, e.selectionEnd]; })()") }
    press = ->(id, from, to, key, value = nil) {
      s.execute_script("(() => { const e = document.getElementById('#{id}'); #{value ? "e.value = #{value.to_json};" : ''} e.focus(); e.setSelectionRange(#{from}, #{to}); })()")
      s.find(:css, "##{id}").send_keys(key)
      state.(id)
    }
    expect([
      press.('i', 1, 3, :left), press.('i', 1, 3, :right), press.('i', 1, 3, :delete), press.('i', 1, 1, :delete),
      press.('i', 3, 3, :backspace, "a\u{1F600}b"), press.('i', 1, 1, :delete, "a\u{1F600}b"), press.('i', 1, 1, :right, "a\u{1F600}b"),
      press.('t', 4, 4, :home), press.('t', 1, 1, :end), press.('i', 0, 0, :backspace)
    ]).to eq([
      ['hello', 1, 1], ['hello', 3, 3], ['hlo', 1, 1], ['ho', 1, 1], ['ab', 1, 1], ['ab', 1, 1], ["a\u{1F600}b", 3, 3],
      ["ab\ncd", 3, 3], ["ab\ncd", 2, 2], ["a\u{1F600}b", 0, 0]
    ])
  end

  # Shift extends the selection from its anchor, its direction following; Ctrl+Home / Ctrl+End go to the value's ends;
  # `maxlength` takes as much of the typed text as it has room for, a surrogate pair whole or not at all, leaving the
  # rest of the value whole (0 takes nothing); Delete and the arrows step a grapheme cluster, Backspace a code point but
  # an emoji sequence or a flag whole.
  it 'extends, cuts and steps as Chrome does' do
    html = "<!DOCTYPE html><meta charset=utf-8><input id=i value=abcdef><textarea id=t>ab\ncd</textarea><input id=m maxlength=5><input id=z maxlength=0><input id=g>"
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    state = ->(id) { s.evaluate_script("(() => { const e = document.getElementById('#{id}'); return [e.value, e.selectionStart, e.selectionEnd, e.selectionDirection]; })()") }
    select = ->(id, from, to, direction = 'none', value = nil) {
      s.execute_script("(() => { const e = document.getElementById('#{id}'); #{value ? "e.value = #{value.to_json};" : ''} e.focus(); e.setSelectionRange(#{from}, #{to}, '#{direction}'); })()")
    }
    keys = ->(id, *k) { s.find(:css, "##{id}").send_keys(*k); state.(id)[0..2] }
    got = []
    select.('i', 2, 2)
    got << keys.('i', [:shift, :left]) << keys.('i', [:shift, :left]) << keys.('i', [:shift, :right])
    select.('i', 2, 4, 'forward')
    got << keys.('i', [:shift, :left])
    select.('t', 5, 5)
    got << keys.('t', [:control, :home])
    select.('t', 0, 0)
    got << keys.('t', [:control, :end])
    select.('t', 4, 4)
    got << keys.('t', [:shift, :home])
    [['abcde', 0, 0, 'X'], ['abcdefg', 7, 7, 'h'], ['ab', 1, 1, 'XYZW'], ['abcd', 4, 4, "\u{1F600}"], ['abcde', 1, 3, 'XYZ']].each do |value, from, to, text|
      select.('m', from, to, 'none', value)
      got << keys.('m', text)
    end
    select.('z', 0, 0)
    got << keys.('z', 'q')
    [["ae\u0301b", 1, :delete], ["ae\u0301b", 3, :left], ["a\u{1F1EF}\u{1F1F5}b", 5, :left], ["a\u{1F1EF}\u{1F1F5}b", 5, :backspace],
     ["ae\u0301b", 3, :backspace], ["a\u{1F44D}\u{1F3FD}b", 5, :backspace]].each do |value, at, key|
      select.('g', at, at, 'none', value)
      got << keys.('g', key)
    end
    expect(got).to eq([
      ['abcdef', 1, 2], ['abcdef', 0, 2], ['abcdef', 1, 2], ['abcdef', 2, 3], ["ab\ncd", 0, 0], ["ab\ncd", 5, 5], ["ab\ncd", 3, 4],
      ['abcde', 0, 0], ['abcdefg', 7, 7], ['aXYZb', 4, 4], ['abcd', 4, 4], ['aXYde', 3, 3], ['', 0, 0],
      ['ab', 1, 1], ["ae\u0301b", 1, 1], ["a\u{1F1EF}\u{1F1F5}b", 1, 1], ['ab', 1, 1], ['aeb', 2, 2], ['ab', 1, 1]
    ])
  end

  # A value written by another realm's code moves the style state of the control's own realm, whose `:placeholder-shown`
  # rule stops applying.
  it "restyles a frame's control a parent's script writes" do
    html = <<~HTML
      <!DOCTYPE html><iframe id=f srcdoc="<style>input{width:100px} input:placeholder-shown{width:300px}</style><input id=i placeholder=p>"></iframe>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    expect(s.evaluate_script(<<~JS)).to eq(%w[300px 100px])
      (() => {
        const w = document.getElementById('f').contentWindow, i = w.document.getElementById('i');
        const before = w.getComputedStyle(i).width;
        document.body.offsetWidth;   // (…this realm's own read between, its layout this realm's)
        i.value = 'x';
        document.body.offsetWidth;
        return [before, w.getComputedStyle(i).width];
      })()
    JS
  end

  # execCommand types at the selection a script reads — its start where none was set — and its `input` event's data is
  # what went in: as much as `maxlength` has room for; insertText into a number field too, not a date's.
  it 'types an execCommand at the selection a script reads' do
    html = <<~HTML
      <!doctype html><meta charset=utf-8><body><input id=i value=abc><textarea id=t>abc</textarea><input id=e type=email value=a@b><input id=m maxlength=3 value=ab><input id=n type=number><input id=d type=date>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    expect(s.evaluate_script(<<~JS)).to eq(['Xabc,1', 'Xabc,1', 'Qa@b,Q', 'abX,X', '5', 'false,'])
      (() => {
        const $ = (q) => document.querySelector(q), R = [];
        let e = $('#i'); e.focus(); document.execCommand('insertText', false, 'X'); R.push([e.value, e.selectionStart].join());
        e = $('#t'); e.focus(); document.execCommand('insertText', false, 'X'); R.push([e.value, e.selectionStart].join());
        let d; e = $('#e'); e.focus(); e.addEventListener('input', (ev) => d = ev.data); document.execCommand('insertHTML', false, '<b>Q</b>'); R.push([e.value, d].join());
        let d2; e = $('#m'); e.focus(); e.setSelectionRange(2, 2); e.addEventListener('input', (ev) => d2 = ev.data); document.execCommand('insertText', false, 'XYZ'); R.push([e.value, d2].join());
        e = $('#n'); e.focus(); document.execCommand('insertText', false, '5'); R.push(e.value);
        e = $('#d'); e.focus(); R.push([document.execCommand('insertText', false, '5'), e.value].join());
        return R;
      })()
    JS
  end

  # Ctrl with the arrows, Backspace and Delete goes by a word, as `Selection.modify` does: past the spaces to the end (the
  # start, back) of a word or a run of punctuation; on, a line feed crossed alone; back, a line's start staying (the
  # line feed alone deleted).
  it 'moves and deletes by a word with Ctrl' do
    html = '<!DOCTYPE html><meta charset=utf-8><input id=i><textarea id=t></textarea>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    key = ->(id, value, from, keys, to = from) {
      s.execute_script("(() => { const e = document.getElementById('#{id}'); e.value = #{value.to_json}; e.focus(); e.setSelectionRange(#{from}, #{to}); })()")
      s.find(:css, "##{id}").send_keys(keys)
      s.evaluate_script("(() => { const e = document.getElementById('#{id}'); return [e.value, e.selectionStart, e.selectionEnd]; })()")
    }
    v = 'abc def, ghi.j  kl'
    got = [
      key.('i', v, 18, [:control, :left]), key.('i', v, 16, [:control, :left]), key.('i', v, 9, [:control, :left]), key.('i', v, 7, [:control, :left]),
      key.('i', v, 0, [:control, :right]), key.('i', v, 3, [:control, :right]), key.('i', v, 7, [:control, :right]), key.('i', v, 12, [:control, :right]),
      key.('i', v, 18, [:control, :backspace]), key.('i', v, 9, [:control, :backspace]), key.('i', v, 4, [:control, :delete]), key.('i', v, 7, [:control, :delete]),
      key.('i', v, 2, [:control, :shift, :right]),
      key.('t', "ab cd\nef gh", 6, [:control, :left]), key.('t', "ab cd\nef gh", 5, [:control, :right]), key.('t', "ab cd\nef gh", 6, [:control, :backspace]),
      key.('i', 'abc def', 5, [:control, :backspace], 6)
    ]
    expect(got).to eq([
      [v, 16, 16], [v, 13, 13], [v, 7, 7], [v, 4, 4], [v, 3, 3], [v, 7, 7], [v, 8, 8], [v, 13, 13],
      ['abc def, ghi.j  ', 16, 16], ['abc defghi.j  kl', 7, 7], ['abc , ghi.j  kl', 4, 4], ['abc def ghi.j  kl', 7, 7], [v, 2, 3],
      ["ab cd\nef gh", 6, 6], ["ab cd\nef gh", 6, 6], ["ab cdef gh", 5, 5], ['abc df', 5, 5]
    ])
  end

  # `beforeinput` comes for every editing keystroke, `input` only where the value changed: not for a Backspace at the
  # start, a Delete at the end, a keystroke `maxlength` or a number field's text refuses (Chrome).
  it 'fires input only where the value changed' do
    html = '<!DOCTYPE html><input id=i value=ab><input id=m maxlength=2 value=ab><input id=n type=number value=1>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.execute_script("window.log = []; for (const id of ['i', 'm', 'n']) for (const t of ['beforeinput', 'input']) document.getElementById(id).addEventListener(t, (e) => log.push(id + ':' + t + ':' + e.inputType));")
    run = ->(id, from, *keys) {
      s.execute_script("(() => { const e = document.getElementById('#{id}'); e.focus(); if (e.type !== 'number') e.setSelectionRange(#{from}, #{from}); window.log = []; })()")
      s.find(:css, "##{id}").send_keys(*keys)
      s.evaluate_script('window.log')
    }
    expect([run.('i', 0, :backspace), run.('i', 2, :delete), run.('m', 2, 'x'), run.('n', 0, :end, 'e', '-', '-')]).to eq([
      ['i:beforeinput:deleteContentBackward'], ['i:beforeinput:deleteContentForward'], ['m:beforeinput:insertText'],
      %w[n:beforeinput:insertText n:input:insertText n:beforeinput:insertText n:input:insertText n:beforeinput:insertText]
    ])
  end

  # A word step with a selection goes from its focus; Ctrl+Backspace / Ctrl+Delete over a selection delete it as
  # `deleteContent…`; Ctrl+Shift+Backspace deletes to the line's start (`deleteSoftLineBackward`), Ctrl+Shift+Delete
  # nothing (at a line's start, the line feed alone); a password field's words are its whole value; Alt+ArrowLeft and
  # Meta+ArrowLeft move nothing (Chrome on Linux).
  it 'steps words from the focus, a password whole' do
    html = '<!DOCTYPE html><meta charset=utf-8><input id=i><input id=p type=password><textarea id=t></textarea>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.execute_script("window.types = []; for (const id of ['i', 'p', 't']) document.getElementById(id).addEventListener('beforeinput', (e) => types.push(e.inputType));")
    key = ->(id, value, from, to, direction, keys) {
      s.execute_script("(() => { const e = document.getElementById('#{id}'); e.value = #{value.to_json}; e.focus(); e.setSelectionRange(#{from}, #{to}, '#{direction}'); window.types = []; })()")
      s.find(:css, "##{id}").send_keys(keys)
      s.evaluate_script("(() => { const e = document.getElementById('#{id}'); return [e.value, e.selectionStart, e.selectionEnd, ...types]; })()")
    }
    v = 'abc def, ghi.j  kl'
    got = [
      key.('i', v, 5, 10, 'forward', [:control, :left]), key.('i', v, 1, 6, 'forward', [:control, :left]),
      key.('i', v, 5, 10, 'backward', [:control, :right]), key.('i', v, 5, 10, 'backward', [:control, :left]),
      key.('i', v, 5, 10, 'forward', [:control, :backspace]), key.('i', v, 5, 10, 'forward', [:control, :delete]),
      key.('i', v, 10, 10, 'none', [:control, :shift, :delete]), key.('i', v, 10, 10, 'none', [:control, :shift, :backspace]),
      key.('t', "ab cd\nef gh", 10, 10, 'none', [:control, :shift, :backspace]),
      key.('p', v, 10, 10, 'none', [:control, :left]), key.('p', v, 5, 5, 'none', [:control, :right]),
      key.('p', v, 10, 10, 'none', [:control, :backspace]), key.('p', v, 10, 10, 'none', [:control, :delete]),
      key.('i', v, 10, 10, 'none', [:alt, :left]), key.('i', v, 10, 10, 'none', [:meta, :left]),
      key.('t', "ab cd\nef gh", 6, 6, 'none', [:control, :shift, :backspace])
    ]
    expect(got).to eq([
      [v, 9, 9], [v, 4, 4], [v, 7, 7], [v, 4, 4],
      ['abc dhi.j  kl', 5, 5, 'deleteContentBackward'], ['abc dhi.j  kl', 5, 5, 'deleteContentForward'],
      [v, 10, 10], ['hi.j  kl', 0, 0, 'deleteSoftLineBackward'], ["ab cd\nh", 6, 6, 'deleteSoftLineBackward'],
      [v, 0, 0], [v, 18, 18], ['hi.j  kl', 0, 0, 'deleteWordBackward'], ['abc def, g', 10, 10, 'deleteWordForward'],
      [v, 10, 10], [v, 10, 10], ['ab cdef gh', 5, 5, 'deleteSoftLineBackward']
    ])
  end

  # A key's default action takes the element as its keydown left it: a listener that removes a link's `href` or makes
  # a number field read-only stops the activation, the step.
  it 'takes a default action on the element its keydown left' do
    html = <<~HTML
      <!DOCTYPE html><a id=a href="#z">link</a><input id=n type=number value=1><script>
        window.log = [];
        a.addEventListener('keydown', () => a.removeAttribute('href'));
        a.addEventListener('click', () => log.push('click'));
        n.addEventListener('keydown', () => { n.readOnly = true; });
        n.addEventListener('input', () => log.push('input'));
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.find(:css, '#a').send_keys(:enter)
    s.find(:css, '#n').send_keys(:up)
    expect(s.evaluate_script('[log, n.value]')).to eq([[], '1'])
  end

  # An Arrow on a number field steps its value — `input` where the VALUE moved, not its raw text alone (a typed "5." at
  # its max stepped to "5" is "5" still) — and commits the edit, typed or stepped: `change` where the value moved since
  # it last was, the field keeping focus, its blur firing none again. Chrome 155.
  it 'commits a number field edit as its Arrow steps it' do
    s = simulated_session(->(_env) {
      [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset="utf-8"><body><input id="a" type="number">' \
        '<input id="b" type="number" value="1"><input id="m" type="number" max="5"><input id="z">']]
    })
    s.visit '/'
    s.execute_script(<<~JS)
      window.L = [];
      for (const id of ['a', 'b', 'm']) {
        const e = document.getElementById(id);
        for (const t of ['input', 'change']) e.addEventListener(t, () => L.push(`${id}:${t}:${e.value}`));
      }
    JS
    s.find(:css, '#a').send_keys('3', :up)
    s.find(:css, '#b').send_keys(:up)
    s.find(:css, '#m').send_keys('5', '.', :up)
    s.find(:css, '#z').click
    expect(s.evaluate_script('L')).to eq(%w[a:input:3 a:input:4 a:change:4 b:input:2 b:change:2 m:input:5 m:input:5 m:change:5])

    # (…one that ends in its decimal point too, blurred: Chrome, Firefox)
    s.execute_script("m.value = ''")
    s.find(:css, '#m').send_keys('4', '.')
    s.find(:css, '#z').click
    expect(s.evaluate_script('L.at(-1)')).to eq('m:change:4')
  end

  # …after a `beforeinput` with the value it is to have — none where it stays, at its max. Chrome 159, whose `inputType` it
  # is, and which it cancels by; Firefox 162's `insertReplacementText` can't be.
  it "tells the value an Arrow steps a number field to, where it steps" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><meta charset=utf-8><input id=n type=number value=7 max=9 step=2 min=1>']] })
    s.visit '/'
    s.execute_script(<<~JS)
      window.log = [];
      n.addEventListener('beforeinput', (e) => {
        log.push([e.inputType, e.data, n.value]);
        if (e.data === '5') e.preventDefault();
      });
    JS
    s.find(:css, '#n').send_keys(:up, :up, :down, :down)
    expect(s.evaluate_script('[log, n.value]')).to eq([[['insertText', '9', '7'], ['insertText', '7', '9'], ['insertText', '5', '7']], '7'])
  end

  # A character typed with Shift held is the one its key types so on a US keyboard (WebDriver's shifted keys) — `!` for
  # `1`, `:` for `;`, a capital for a letter — with that key's `code` and `keyCode`; a character no such key types
  # (`ß`, `é`) is typed as it is, with no code and `keyCode` 0. Chrome through chromedriver, but for those last ones'
  # `key`: it reports '' where WebDriver says the character itself.
  it "types the character a key types with Shift held, and the key's code" do
    html = <<~HTML
      <!DOCTYPE html><meta charset=utf-8><input id=i><script>
        window.__k = [];
        document.getElementById('i').addEventListener('keydown', (e) => { if (e.key !== 'Shift') __k.push([e.key, e.code, e.keyCode].join('/')); });
      </script>
    HTML
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.find(:css, '#i').send_keys([:shift, '1'], [:shift, 'a'], [:shift, 'ß'], [:shift, ';'], 'b', '1', [:shift, 'é'], [:shift, 'si'])
    expect(s.evaluate_script("[document.getElementById('i').value, __k]")).to eq([
      '!Aß:b1éSI',
      %w[!/Digit1/49 A/KeyA/65 ß//0 :/Semicolon/186 b/KeyB/66 1/Digit1/49 é//0 S/KeyS/83 I/KeyI/73]
    ])
  end
  # A textarea's value never holds a CR: `setRangeText` and a driver's fill put CR LF and CR in as LF — the former's
  # selection placed by the replacement as it was given, clamped to the value (Chrome: ["1\n2\n3b", 0, 6]), the latter as
  # the `value` setter normalizes.
  it "keeps a textarea's value free of CRs, however text goes in" do
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, ['<!DOCTYPE html><textarea id=t>ab</textarea><textarea id=u></textarea>']] })
    s.visit '/'
    s.execute_script("document.getElementById('t').setRangeText('1\\r\\n2\\r3', 0, 1, 'select')")
    s.find(:css, '#u').set("a\r\nb")
    expect(s.evaluate_script("(() => { const t = document.getElementById('t'); return [t.value, t.selectionStart, t.selectionEnd, document.getElementById('u').value]; })()"))
      .to eq(["1\n2\n3b", 0, 6, "a\nb"])
  end
  # Keys sent to a container that takes no focus go to the focused element inside it, whatever the container's tag
  # (chromedriver refuses such a target; this driver hands the keys on).
  it 'hands the keys a focusless container is sent to the element focused inside it' do
    html = '<!DOCTYPE html><meta charset=utf-8><section id=s><input id=i></section><ul id=u><li><input id=j></li></ul>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.execute_script("document.getElementById('i').focus()")
    s.find(:css, '#s').send_keys('x')
    s.execute_script("document.getElementById('j').focus()")
    s.find(:css, '#u').send_keys('y')
    expect(s.evaluate_script("[document.getElementById('i').value, document.getElementById('j').value]")).to eq(%w[x y])
  end
  # …but a container that takes focus (a `tabindex` list) takes it, and the keys: WebDriver's keyboard-interactable.
  it 'focuses a focusable container the keys are sent to' do
    html = '<!DOCTYPE html><meta charset=utf-8><ul id=u tabindex=0><li><input id=i></li></ul>' \
           '<script>window.__k = []; document.addEventListener("keydown", (e) => __k.push(e.target.id));</script>'
    s = simulated_session(->(_env) { [200, {'content-type' => 'text/html'}, [html]] }).tap {|session| session.visit '/' }
    s.execute_script("document.getElementById('i').focus()")
    s.find(:css, '#u').send_keys('x')
    expect(s.evaluate_script("[document.activeElement.id, document.getElementById('i').value, __k.join()]")).to eq(['u', '', 'u'])
  end
end

