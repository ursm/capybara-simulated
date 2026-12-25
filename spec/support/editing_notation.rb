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

  # What is left of `markup` once `keys` are sent to the host's selection.
  def after_keys(session, markup, *keys)
    session.execute_script("setHost(#{markup.to_json})")
    session.driver.send_keys(*keys)
    session.evaluate_script('readHost()')
  end
end
