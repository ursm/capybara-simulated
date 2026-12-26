# frozen_string_literal: true

require_relative 'session_teardown'

# A page the Typed OM is read in, and its values as text: the interface's name (without `CSS`, a base CSSStyleValue
# `Style`) and the serialization, `UnitValue 1px`.
module TypedOMPage
  HTML = <<~HTML
    <!DOCTYPE html><meta charset="utf-8"><style></style><body><script>
      const show = (v) => {
        if (v === undefined || v === null || typeof v === 'boolean' || typeof v === 'number' || typeof v === 'string') return v ?? null;
        if (Array.isArray(v)) return v.map(show);
        return `${v.constructor.name.slice(3).replace(/^StyleValue$/, 'Style')} ${v}`;
      };
      const E = (css = '') => {
        const e = document.createElement('div');
        e.style.cssText = css;
        return document.body.appendChild(e);
      };
      const name = (f) => { try { f(); return 'none'; } catch (e) { return e.name; } };
      const each = (expressions) => expressions.map((s) => { try { return show((0, eval)(s)); } catch (e) { return `! ${e.name}`; } });
    </script></body>
  HTML

  def typed_om_session
    simulated_session(->(_env) { [200, {'content-type' => 'text/html; charset=utf-8'}, [HTML]] }).tap {|s| s.visit '/' }
  end

  # What each expression answers, by it.
  def answers_of(session, expressions)
    expressions.zip(session.evaluate_script("each(#{JSON.generate(expressions)})")).to_h
  end
end
