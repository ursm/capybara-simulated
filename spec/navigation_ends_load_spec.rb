# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/session_teardown'

# A document a script navigates between its parse and its `load` loads no more: its readiness is `complete` there and then, and
# neither its `load`, its `pageshow` nor its container's `load` fires, though the navigation makes no document in its place.
# Chrome 159 and Firefox 162 alike (2026-12-27), where HTML's "abort a document" ends an active parser alone. A link's or a
# form's navigation is a task to come (HTML "plan to navigate"): the document is `complete` as that has asked it whether it may be
# unloaded, as Firefox has it — Chrome asks at once for a link, and has a form's document `complete` at once.
RSpec.describe 'a document navigated before its load' do
  let(:pages) { {'/x' => logger('x')} }
  let(:requests) { [] }
  let(:session) {
    simulated_session(lambda {|env|
      requests << env['PATH_INFO']
      case env['PATH_INFO']
      when '/none'     then [204, {}, []]
      when '/download' then [200, {'content-type' => 'application/octet-stream', 'content-disposition' => 'attachment'}, ['x']]
      when /\.js/      then sleep(0.1) if env['PATH_INFO'] == '/slow.js'
                            [200, {'content-type' => 'text/javascript'}, [pages.fetch(env['PATH_INFO'])]]
      else [200, {'content-type' => 'text/html'}, ["<!doctype html><meta charset=\"utf-8\">#{pages.fetch(env['PATH_INFO'], '')}"]]
      end
    })
  }

  def logger(name, run = nil)
    <<~HTML
      <script>
        var L = (s) => { localStorage.log = (localStorage.log || '') + s + ' '; };
        for (const type of ['load', 'pageshow', 'pagehide']) addEventListener(type, () => L('#{name}:' + type));
        document.onreadystatechange = () => L('#{name}:' + document.readyState);
        #{"addEventListener('DOMContentLoaded', () => { L('in'); #{run}; L('out'); });" if run}
      </script>
    HTML
  end

  def log
    session.evaluate_async_script('setTimeout(arguments[0], 200)')
    session.evaluate_script('localStorage.log').split
  end

  # …and nothing of the page it was, which is left first.
  def forget
    session.visit '/blank'
    session.execute_script('localStorage.clear()')
  end

  # …of a frame whose document runs `run` as its parse is over.
  def log_of(run)
    pages['/']  = "<script>onload = () => { localStorage.log += 'page ' }</script><iframe src=\"/f\" onload=\"localStorage.log += 'c '\"></iframe>"
    pages['/f'] = logger('f', run)
    session.visit '/'
    log
  end

  next_document = %w[f:interactive in f:complete out f:pagehide x:interactive x:complete x:load c x:pageshow page]
  nothing       = %w[f:interactive in f:complete out page]
  linked        = %w[f:interactive in out f:complete f:pagehide x:interactive x:complete x:load c x:pageshow page]
  linked_away   = %w[f:interactive in out f:complete page]
  loaded        = %w[f:interactive in out f:complete f:load c f:pageshow page]
  link          = "const a = document.createElement('a'); a.href = '%s'; document.body.append(a); a.click()"
  form          = "const f = document.createElement('form'); f.action = '%s'; document.body.append(f); f.submit()"
  {
    "location.href = '/x'"                 => next_document,
    "open('/x', '_self')"                  => next_document,
    "frameElement.src = '/x'"              => next_document,
    format(link, '/x')                     => linked,
    "location.href = '/none'"              => nothing,
    "location.href = '/download'"          => nothing,
    "frameElement.src = '/none'"           => nothing,
    "navigation.navigate('/none')"         => nothing,
    format(link, '/none')                  => linked_away,
    'stop()'                               => nothing,
    # …but not for a navigation that begins none of it.
    "location.hash = 'z'"                                                     => loaded,
    "location.href = 'javascript:void 0'"                                     => loaded,
    "navigation.onnavigate = (e) => e.preventDefault(); location.href = '/x'" => loaded
  }.each do |run, expected|
    it "is loaded no more, or as before, after #{run}" do
      expect(log_of(run)).to eq(expected)
    end
  end

  # …nor for a form submitted in it, whose navigation is a task to come, but which comes before its load.
  it 'is loaded no more by a form it submits' do
    expect(log_of(format(form, '/x')).grep(/load|\Ac\z/)).to eq(%w[x:load c])
  end

  it 'is loaded no more by one that makes no document' do
    expect(log_of(format(form, '/none'))).to eq(%w[f:interactive in out page f:complete])
  end

  it 'reloads with no load of the one left' do
    expect(log_of("if (!localStorage.once) { localStorage.once = 1; location.reload(); }")).to eq(
      %w[f:interactive in f:complete out f:pagehide f:interactive in out f:complete f:load c f:pageshow page]
    )
  end

  # …at any number of them: none of the documents left has one of its container's either.
  it 'reloads so over and over' do
    run = 'localStorage.times = +(localStorage.times || 0) + 1; if (localStorage.times < 4) navigation.reload()'
    expect(log_of(run).grep(/load|\Ac\z/)).to eq(%w[f:load c])
  end

  # …nor holds it the page's, where its load waited for something of its own: a script, an image, a frame in it.
  it "leaves its page's load to come, whatever its own waited for" do
    pages['/slow.js'] = '0'
    pages['/wait']    = '<script src="/slow.js"></script>'
    waits = ['<script async src="/slow.js"></script>', '<img src="/slow.js">', '<iframe src="/wait"></iframe>']
    [*waits.product(["location.href = '/none'"]), *["location.href = '/download'", "location.href = 'mailto:a@b'", format(link, '/none'), format(form, '/none')].map {|by| [waits.first, by] }].each do |wait, by|
      pages['/']  = '<script>L = (s) => { localStorage.log = (localStorage.log || "") + s + " " }; onload = () => L("page")</script><iframe src="/f" onload="L(\'c\')"></iframe>'
      pages['/f'] = "#{logger('f')}<body>#{wait}<script>setTimeout(() => { #{by} }, 20)</script>"
      session.visit '/'
      expect((log + log).uniq).to eq(%w[f:interactive f:complete page]), "#{wait} #{by}"
      forget
    end
  end

  # What is written after a form is submitted loads ahead of its navigation (Chrome 159, Firefox 162).
  it 'loads what it is opened and written with, a form submitted before that' do
    written = "document.open(); document.write('<script>onload = () => L(\"w\")<' + '/script>'); document.close()"
    submit  = "#{format(form, '/none')}; #{written}"
    expect(log_of(submit)).to include('w')
    forget
    ["addEventListener('load', () => setTimeout(() => { #{submit} }, 20), {once: true})", submit].each do |run|
      pages['/'] = logger('p', run)
      session.visit '/'
      expect(log).to include('w')
      forget
    end
  end

  # A form a frame submits in itself holds the load of no document around it, however deep the frame, its request still to come —
  # nor where the page goes back first.
  it 'leaves the loads around it to come before its request, for a form' do
    page_log   = '<script>L = (s) => { localStorage.log = (localStorage.log || "") + s + " " }; onload = () => L("page:" + frames[0].location.pathname); onbeforeunload = () => L("page:asked")</script>'
    pages['/f'] = logger('f', format(form, '/x'))
    pages['/m'] = '<script>onload = () => parent.L("m:" + frames[0].location.pathname)</script><iframe src="/f"></iframe>'
    pages['/']  = "#{page_log}<iframe src=\"/m\"></iframe>"
    session.visit '/'
    expect(log.grep(/^m:|^page|^x:load/)).to eq(%w[m:/f page:/m x:load])
    forget
    pages['/f'] = logger('f', "#{format(form, '/x')}; history.back()")
    pages['/']  = "#{page_log}<iframe src=\"/f\"></iframe>"
    session.visit '/'
    expect(log.grep(/^page/)).to eq(%w[page:/f page:asked])
  end

  # …nor where a later task navigates one of them, or removes it, before the host has made the request.
  it 'leaves the loads around it to come before what a later task does, for a form' do
    page = '<script>L = (s) => { localStorage.log = (localStorage.log || "") + s + " " }; for (const t of ["load", "pageshow"]) addEventListener(t, () => L("page:" + t))</script>'
    click   = "parent.eval('#{format(link, '/none').gsub("'", '"')}')"
    submits = "parent.eval('#{format(form, '/none').gsub("'", '"')}')"
    ["parent.location = '/none'", "parent.location = 'mailto:a@b'", "parent.location = '/x'", 'parent.location.reload()', click, submits].each do |by|
      pages['/']  = "#{page}<iframe src=\"/f\"></iframe>"
      pages['/f'] = logger('f', "if (!localStorage.once) { localStorage.once = 1; #{format(form, '/none')}; parent.setTimeout(() => { #{by} }) }")
      session.visit '/'
      expect(log.grep(/^page/).first(2)).to eq(%w[page:load page:pageshow]), by
      forget
    end
    pages['/m'] = '<script>onload = () => top.L("m:load")</script><iframe src="/f"></iframe>'
    ["parent.setTimeout(() => { parent.location = '/none' })", "top.setTimeout(() => { top.location = '/none' })", "top.setTimeout(() => { top.document.querySelector('iframe').remove() })"].each do |by|
      pages['/']  = "#{page}<iframe src=\"/m\" onload=\"L('c')\"></iframe>"
      pages['/f'] = logger('f', "#{format(form, '/none')}; #{by}")
      session.visit '/'
      expect(log.grep(/^page|^m|\Ac\z/)).to eq(%w[m:load c page:load page:pageshow]), by
      forget
    end
  end

  # A link or a form navigates in a task to come, so its document is parsed to its end (Firefox and the text; Chrome ends the
  # parse there and then), and a `mailto:` one ends nothing of it (the same two; Chrome drops its load. `location`'s both drop).
  it 'is parsed to its end, by a link or a form' do
    session.visit '/blank'
    ['/none', '/download', 'mailto:a@b'].product([link, form]).each do |url, by|
      body = "<body><script>#{format(by, url)}</script><i id=\"after\"></i><script>L(!!document.getElementById('after'))</script>"
      pages['/'] = "#{logger('p')}#{body}"
      session.visit '/'
      expect(log).to eq(['true', 'p:interactive', 'p:complete', *(%w[p:load p:pageshow] if url.start_with?('mailto'))]), "#{url} #{by}"
      forget
      pages['/f'] = "#{logger('f')}#{body}"
      pages['/']  = "<script>onload = () => { localStorage.log += 'page ' }</script><iframe src=\"/f\" onload=\"localStorage.log += 'c '\"></iframe>"
      session.visit '/'
      expect(log).to eq(['true', 'f:interactive', 'f:complete', *(%w[f:load c f:pageshow] if url.start_with?('mailto')), 'page']), "#{url} #{by}"
      forget
    end
  end

  it "goes on with the navigation, whatever its readystatechange listener stops" do
    ['stop()', "document.open(); document.write('w'); document.close()"].each do |run|
      log_of("#{format(form, '/x')}; document.onreadystatechange = () => { #{run} }")
      expect(requests.last).to eq('/x'), run
      forget
    end
  end

  # …and what is written in its place, a navigation of it begun and come to nothing, has its container's load before its own
  # `pageshow`, as any document of a frame's has.
  it "is written over with a document whose container's load comes before its pageshow" do
    written = "document.open(); document.write('<script>for (const t of [`load`, `pageshow`]) addEventListener(t, () => L(`w:` + t))<' + '/script>'); document.close()"
    ["location.href = '/none'", format(link, '/none'), 'stop()'].each do |by|
      expect(log_of("#{by}; #{written}").last(4)).to eq(%w[w:load c w:pageshow page]), by
      forget
    end
  end

  it 'can be opened and written again, and loads then' do
    written = "document.open(); document.write('<script>L(1)<' + '/script>'); document.close()"
    ["location.href = '/none'", 'stop()'].each do |ended|
      expect(log_of("#{ended}; setTimeout(() => { #{written} }, 50)")).to include('1', 'c')
    end
  end

  # …the page itself, at a visit too, which waits for no load to come.
  it "is a page's own, whose navigation makes no document" do
    pages['/'] = logger('p', "location.href = '/none'")
    session.visit '/'
    expect(log).to eq(%w[p:interactive in p:complete out])
    expect(requests).to eq(%w[/ /none])
    expect(session).to have_current_path('/')
  end

  it 'is a page a link leaves' do
    pages['/'] = logger('p', format(link, '/x'))
    session.visit '/'
    expect(log).to eq(%w[p:interactive in out p:complete p:pagehide x:interactive x:complete x:load x:pageshow])
  end

  # A link's or a form's document is still as it was as it is asked whether it may be unloaded (Firefox and the text).
  it 'is asked whether it may be unloaded before that, by a link or a form' do
    [link, form].each do |by|
      asks = "onbeforeunload = () => L('asked:' + document.readyState); #{format(by, '/none')}"
      # (…the page's load ahead of the asking for a form: Chrome, Firefox having it after)
      expect(log_of(asks) - %w[page]).to eq(%w[f:interactive in out asked:interactive f:complete])
      expect(log).to include('page')
      forget
      pages['/'] = logger('p', asks)
      session.visit '/'
      expect(log.last(5)).to eq(%w[p:interactive in out asked:interactive p:complete])
      forget
    end
  end

  # …and one whose `navigate` event is canceled, or intercepted, is no navigation: the load comes, as in Firefox and the text,
  # where Chrome has given it up for a form's. (…the page's comes first for a form: it waits for none, whatever becomes of that)
  it 'loads where a listener cancels the navigation of a form or a link' do
    [link, form].product(['e.preventDefault()', 'e.intercept()']).each do |by, listener|
      expect(log_of("navigation.onnavigate = (e) => #{listener}; #{format(by, '/x')}") - %w[page]).to eq(loaded - %w[page])
      expect(log).to include('page')
      forget
      pages['/'] = logger('p', "navigation.onnavigate = (e) => #{listener}; #{format(by, '/x')}")
      session.visit '/'
      expect(log.last(5)).to eq(%w[in out p:complete p:load p:pageshow])
      forget
    end
  end

  # …the page's after that event, and after the frame is asked whether it may be unloaded, where nothing is due before the
  # submission's task (Chrome 159, Firefox 162).
  it "is followed by its page's load, for a form submitted once it is parsed" do
    pages['/slow.js'] = '0'
    submit = ->(listener) { "addEventListener('load', () => L('f:load')); setTimeout(() => { #{listener}; #{format(form, '/none')} }, 20)" }
    {
      "navigation.onnavigate = (e) => { L('navigate'); e.preventDefault() }" => %w[navigate f:load c page],
      "navigation.onnavigate = () => L('navigate')"                         => %w[navigate page],
      "onbeforeunload = () => L('asked')"                                   => %w[asked page]
    }.each do |listener, order|
      pages['/']  = '<script>L = (s) => { localStorage.log = (localStorage.log || "") + s + " " }; onload = () => L("page")</script><iframe src="/f" onload="L(\'c\')"></iframe>'
      pages['/f'] = "<script>L = parent.L</script><body><img src=\"/slow.js\"><script>#{submit.(listener)}</script>"
      session.visit '/'
      expect(log).to eq(order), listener
      forget
    end
  end

  # The container's `load` comes after the document's own, one a script navigated its frame to too, where that waits for a script.
  it "has its container's load follow the load of the document a script navigates its frame to" do
    pages['/slow.js'] = "L('slow')"
    pages['/x']       = "#{logger('x')}<script async src=\"/slow.js\"></script>"
    ["location.href = '/x'", "setTimeout(() => { location.href = '/x' }, 300)"].each do |run|
      log_of(run)
      expect(log.grep(/slow|x:load|\Ac\z|x:pageshow/).last(4)).to eq(%w[slow x:load c x:pageshow])
      forget
    end
  end

  # …by a deferred script or a module: what is in of the deferred scripts after it runs, and its `DOMContentLoaded` fires, but no
  # load — HTML's and Firefox's, Chrome running none of it — and no module, in either.
  it "has the deferred scripts after the one that navigates it run, but no module" do
    pages['/a.js'] = "location.href = '/none'; L('a')"
    pages['/b.js'] = "L('b')"
    pages['/']     = "#{logger('p', '0')}<script defer src=\"/a.js\"></script><script defer src=\"/b.js\"></script>"
    session.visit '/'
    expect(log).to eq(%w[p:interactive a b in out p:complete])
    forget
    pages['/'] = "#{logger('p', '0')}<script type=\"module\">location.href = '/none'; L('m1')</script><script type=\"module\">L('m2')</script>"
    session.visit '/'
    expect(log).to eq(%w[p:interactive m1 p:complete])
  end

  # …and one its parser's end waits for the fetch of never comes: neither engine runs it, and Chrome, as HTML's canceled fetch
  # has it, fires no `DOMContentLoaded` (Firefox does).
  it 'has no deferred script run whose fetch it navigates ahead of' do
    pages['/slow.js'] = "L('slow')"
    ['defer', 'type="module"'].each do |kind|
      pages['/'] = "#{logger('p', '0')}<script #{kind} src=\"/slow.js\"></script><script>setTimeout(() => { location.href = '/none'; L('went') }, 20)</script>"
      session.visit '/'
      expect(log).to eq(%w[p:interactive p:complete went])
      forget
    end
  end

  # A reload asked for as the page is parsed leaves the parse be, in Firefox and the text; Chrome ends it.
  it 'is parsed to its end where it reloads itself' do
    pages['/'] = "#{logger('p', '0')}<script>if (!localStorage.once) { localStorage.once = 1; location.reload(); } L('went')</script><script>L('later')</script>"
    session.visit '/'
    expect(log.take_while {|s| s != 'p:pagehide' }).to eq(%w[went later p:interactive in out p:complete])
  end
end
