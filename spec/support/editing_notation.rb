# frozen_string_literal: true

# An editing host's markup with the selection's ends written in it, as the specs of the editor's keys give and expect it:
# `[` and `]` in a text, `{` and `}` between nodes, and a caret as it is read back `^` in a text, `|` between nodes.
module EditingNotation
  SCRIPT = <<~'JS'
    const host = document.getElementById('e');
    function setHost(markup) {
      host.innerHTML = markup;
      host.focus();
      const ends = {};
      for (;;) {
        const texts = document.createTreeWalker(host, NodeFilter.SHOW_TEXT);
        let text, at = -1;
        while ((text = texts.nextNode()) && (at = text.data.search(/[[\]{}]/)) < 0);
        if (!text) break;
        const mark = text.data[at];
        text.deleteData(at, 1);
        let place = [text, at];
        if ('{}'.includes(mark)) {
          const parent = text.parentNode;
          if (at > 0 && at < text.length) text.splitText(at);
          place = [parent, [...parent.childNodes].indexOf(text) + (at > 0 ? 1 : 0)];
          if (!text.data) text.remove();
        }
        ends['[{'.includes(mark) ? 'from' : 'to'] = place;
      }
      getSelection().setBaseAndExtent(...ends.from, ...ends.to);
    }
    function readHost() {
      const s = getSelection();
      const marks = (node, offset) => {
        const inText = node.nodeType === 3;
        if (s.isCollapsed) return s.focusNode === node && s.focusOffset === offset ? (inText ? '^' : '|') : '';
        const from = s.anchorNode === node && s.anchorOffset === offset, to = s.focusNode === node && s.focusOffset === offset;
        return (from ? (inText ? '[' : '{') : '') + (to ? (inText ? ']' : '}') : '');
      };
      const write = (node) => {
        if (node.nodeType === 3) return Array.from({length: node.length + 1}, (_, i) => marks(node, i) + (node.data[i] ?? '')).join('').replaceAll('\xa0', '&nbsp;');
        const inner = [...node.childNodes].map((child, i) => marks(node, i) + write(child)).join('') + marks(node, node.childNodes.length);
        if (node === host) return inner;
        const [, open, close] = node.cloneNode(false).outerHTML.match(/^(.*?>)(<\/[^>]*>)?$/s);
        return open + inner + (close ?? '');
      };
      return write(host);
    }
  JS

  def self.page(style: '')
    "<!DOCTYPE html><meta charset=utf-8><style>*{font:16px/20px \"Liberation Sans\"}#{style}</style><div id=e contenteditable></div><script>#{SCRIPT}</script>"
  end

  # What is left of `markup` once `edits` are made at the host's selection: keys sent, or an `execCommand` and its value
  # (`{insertHTML: '<b>k</b>'}`).
  def after_keys(session, markup, *edits)
    session.execute_script("setHost(#{markup.to_json})")
    edits.chunk_while {|a, b| !a.is_a?(Hash) && !b.is_a?(Hash) }.each do |run|
      if run.first.is_a?(Hash)
        run.first.each do |command, value|
          session.execute_script('document.execCommand(arguments[0], false, arguments[1])', command, value)
        end
      else
        session.driver.send_keys(*run)
      end
    end
    session.evaluate_script('readHost()')
  end

  # …of each of `cases`, a markup, its edits and what they leave.
  def expect_edits(session, cases)
    got = cases.map {|markup, *edits, _| [markup, *edits, after_keys(session, markup, *edits)] }
    expect(got).to eq(cases)
  end
end
