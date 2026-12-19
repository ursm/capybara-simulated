# frozen_string_literal: true

require 'capybara/simulated'
require_relative 'support/poll_until'
require_relative 'support/session_teardown'

# What an object another realm made, or a node of another document, is to this realm's code — each measured in Chrome 158
# and Firefox 162 (2026-12-14).
RSpec.describe "another realm's animations and document's templates" do
  let(:session) {
    simulated_session(lambda {|env|
      body = env['PATH_INFO'] == '/frame' ? '<p id="p">x</p><template id="t"><p></p></template>' : '<body><iframe id="fr" src="/frame"></iframe><p id="q"></p>'
      [200, {'content-type' => 'text/html'}, ["<!doctype html>#{body}"]]
    })
  }

  before do
    session.visit '/'
    expect(session.evaluate_script("document.getElementById('fr').contentDocument.body.textContent")).to eq('x')
    session.execute_script("window.fw = document.getElementById('fr').contentWindow")
  end

  # (…the parent's own effect made first has the number the frame's has in its own engine)
  it "reads a frame's effect, and copies it, from a parent's members" do
    expect(session.evaluate_script(<<~JS)).to eq([[7, 'both', 'add', 2, 'none'], [7, 'both', 'add', 2], 8, ['0.5'], 99])
      (() => {
        const ours = new KeyframeEffect(document.body, {opacity: [.1, .2, .3]}, 99);
        const k    = new fw.KeyframeEffect(fw.document.body, {opacity: [0, 1]}, {duration: 7, fill: 'both', composite: 'add'});
        const of   = (name, proto, self) => Object.getOwnPropertyDescriptor(proto, name).get.call(self);
        const t    = AnimationEffect.prototype.getTiming.call(k), copy = new KeyframeEffect(k), c = copy.getTiming();
        const read = [t.duration, t.fill, of('composite', KeyframeEffect.prototype, k), KeyframeEffect.prototype.getKeyframes.call(k).length,
                      of('pseudoElement', KeyframeEffect.prototype, k) ?? 'none'];
        AnimationEffect.prototype.updateTiming.call(k, {duration: 8});
        KeyframeEffect.prototype.setKeyframes.call(k, {opacity: ['0.5']});
        return [read, [c.duration, c.fill, copy.composite, copy.getKeyframes().length], k.getTiming().duration,
                k.getKeyframes().map((f) => f.opacity), ours.getTiming().duration];
      })()
    JS
  end

  it "plays a frame's effect in an animation of the parent's" do
    expect(session.evaluate_script(<<~JS)).to eq(['0.25', 'running', true, true, 10_000])
      (() => {
        new KeyframeEffect(document.body, {opacity: [.1, .2]}, 99);
        const target = fw.document.getElementById('p');
        const anim   = new Animation(new fw.KeyframeEffect(target, {opacity: [.25, .25]}, 1e4), document.timeline);
        anim.play();
        return [fw.getComputedStyle(target).opacity, anim.playState, anim instanceof Animation, anim.timeline === document.timeline,
                anim.effect.getTiming().duration];
      })()
    JS
  end

  it "gives an animation of the parent's a frame's effect, taken from the animation that had it" do
    expect(session.evaluate_script(<<~JS)).to eq([true, true, 5, 2, 'finished'])
      (() => {
        new KeyframeEffect(document.body, {opacity: [.1, .2]}, 99);
        const anim   = document.getElementById('q').animate({opacity: [0, 0]}, 1e4);
        const theirs = fw.document.getElementById('p').animate({opacity: [0, 1]}, 5), effect = theirs.effect;
        anim.effect = effect;
        return [anim.effect === effect, theirs.effect === null, effect.getTiming().duration, effect.getKeyframes().length,
                (anim.currentTime = 6, anim.playState)];
      })()
    JS
  end

  # …and the effect shows in its target's document all the same, through the animation that plays it and the next.
  it "shows a frame's effect an animation of the parent's plays, and one of the frame's again" do
    expect(session.evaluate_script(<<~JS)).to eq(['0.7', '1', '0.3', '0.7', [true, true]])
      (() => {
        const target = fw.document.getElementById('p'), shown = () => fw.getComputedStyle(target).opacity;
        const effect = new fw.KeyframeEffect(target, {opacity: [.7, .7]}, 1e4);
        const anim   = document.getElementById('q').animate({opacity: [0, 0]}, 1e4);
        anim.effect  = effect;
        const read   = [shown()], found = [fw.document.getAnimations()[0] === anim, target.getAnimations()[0] === anim];
        anim.cancel();
        read.push(shown());
        anim.play();
        effect.setKeyframes({opacity: [.3, .3]});
        read.push(shown());
        effect.setKeyframes({opacity: [.7, .7]});
        new fw.Animation(effect).play();
        read.push(shown());
        return [...read, found];
      })()
    JS
  end

  # …kept as that animation stands: paused, and at a rate pending until it is ready.
  it "shows a frame's effect paused and reversed with the parent's animation that plays it" do
    session.execute_script(<<~JS)
      const target = fw.document.getElementById('p'), shown = () => +fw.getComputedStyle(target).opacity;
      const frames = async (n) => { while (n--) await new Promise(requestAnimationFrame); };
      (async () => {
        const anim = new Animation(new fw.KeyframeEffect(target, {opacity: [0, 1]}, 1000));
        const real = () => anim.effect.getComputedTiming().progress;
        const near = () => Math.abs(shown() - real()) < .001;
        anim.currentTime = 500;
        anim.play();
        await anim.ready;
        await frames(3);
        const read = [near(), real() > .5];
        anim.pause();
        await anim.ready;
        const paused = shown();
        await frames(3);
        read.push(shown() === paused, near());
        anim.reverse();
        await anim.ready;
        await frames(3);
        read.push(near(), shown() < paused);
        anim.updatePlaybackRate(-2);
        await anim.ready;
        await frames(3);
        read.push(near());
        window.read = read;
      })();
    JS
    poll_until { session.evaluate_script('!!window.read') }
    expect(session.evaluate_script('read')).to eq([true] * 7)
  end

  it "replaces an animation of the parent's a frame's effect shows through, unless it persists" do
    session.execute_script(<<~JS)
      const target = fw.document.getElementById('p'), told = [];
      const over = async (value) => {
        const anim = new Animation(new fw.KeyframeEffect(target, {opacity: [value, value]}, {duration: 1, fill: 'forwards'}));
        anim.onremove = (e) => told.push([value, e instanceof AnimationPlaybackEvent]);
        anim.play();
        await anim.finished;
        return anim;
      };
      const frames = async (n) => { while (n--) await new Promise(requestAnimationFrame); };
      (async () => {
        const first = await over(.25), second = await over(.5);
        await frames(3);
        const states = [first.replaceState, second.replaceState];
        first.persist();
        second.cancel();
        window.read = [...states, first.replaceState, fw.getComputedStyle(target).opacity, told];
      })();
    JS
    poll_until { session.evaluate_script('!!window.read') }
    expect(session.evaluate_script('read')).to eq(['removed', 'active', 'persisted', '0.25', [[0.25, true]]])
  end

  it "shows an effect in the document its target is in, whichever realm made it" do
    expect(session.evaluate_script(<<~JS)).to eq(['0.5', '0.6', ['0.2', '1'], ['1', '0.2'], '0.4', true])
      (() => {
        const p = fw.document.getElementById('p'), q = document.getElementById('q');
        const shown = (el) => el.ownerDocument.defaultView.getComputedStyle(el).opacity;
        const first = new Animation(new KeyframeEffect(p, {opacity: [.5, .5]}, 1e4)); first.play();
        const read = [shown(p)];
        first.cancel();
        const second = new fw.Animation(new fw.KeyframeEffect(q, {opacity: [.6, .6]}, 1e4)); second.play();
        read.push(shown(q));
        second.cancel();
        const moved = q.animate({opacity: [.2, .2]}, 1e4);
        read.push([shown(q), shown(p)]);
        moved.effect.target = p;
        read.push([shown(q), shown(p)]);
        moved.cancel();
        const called = Element.prototype.animate.call(p, {opacity: [.4, .4]}, 1e4);
        read.push(shown(p), Element.prototype.getAnimations.call(p)[0] === called);
        return read;
      })()
    JS
  end

  # The promises and events of an animation are the realm's that made it, and what times it is its own document's engine:
  # the frame it shows in gone, it finishes.
  it "settles an animation of the parent's with a frame's effect, the frame gone" do
    session.execute_script(<<~JS)
      const anim = new Animation(new fw.KeyframeEffect(fw.document.getElementById('p'), {opacity: [0, 1]}, 50));
      window.told = [anim.ready instanceof Promise, anim.finished instanceof Promise];
      const canceled = new Animation(new fw.KeyframeEffect(fw.document.getElementById('p'), {opacity: [0, 1]}, 50));
      canceled.play();
      canceled.finished.catch((e) => told.push(e instanceof DOMException));
      canceled.cancel();
      anim.onfinish = (e) => told.push(e instanceof AnimationPlaybackEvent);
      anim.finished.then(() => told.push('finished'));
      anim.play();
      anim.ready.then(() => document.getElementById('fr').remove());
      told.push(AnimationEffect.prototype.getTiming.call(anim.effect) instanceof Object);
    JS
    poll_until { session.evaluate_script('told.length >= 6') }
    expect(session.evaluate_script('told')).to match_array([true, true, true, true, true, 'finished'])
  end

  it "puts an imported template's contents in the importing document's inert one" do
    expect(session.evaluate_script(<<~JS)).to eq([[true, true, true, true, true]] * 2)
      (() => {
        const markup = '<div><template><p></p><template><b></b></template></template></div>';
        const parsed = new DOMParser().parseFromString(markup, 'text/html').querySelector('div');
        const holder = fw.document.createElement('div');
        holder.innerHTML = markup;
        const framed = holder.firstChild;
        const inert = document.createElement('template').content.ownerDocument;
        return [parsed, framed].map((source) => {
          const theirs  = source.firstChild.content.ownerDocument;
          const content = document.importNode(source, true).firstChild.content, nested = content.lastChild.content;
          return [content.ownerDocument === inert, content.firstChild.ownerDocument === inert, nested.ownerDocument === inert,
                  nested.firstChild.ownerDocument === inert, source.firstChild.content.ownerDocument === theirs && theirs !== inert];
        });
      })()
    JS
  end
end
