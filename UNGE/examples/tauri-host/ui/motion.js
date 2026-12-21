/* Presentation only. Document edits and GPU geometry stay in Rust. */
(() => {
  const { animate, stagger } = window.anime;
  const preference = matchMedia('(prefers-reduced-motion: reduce)');
  const active = new Map();
  function stop(element) {
    active.get(element)?.revert();
    active.delete(element);
  }
  function play(element, values, duration = 180) {
    stop(element);
    if (preference.matches || document.hidden || !element.isConnected) return;
    const animation = animate(element, {
      ...values, duration, ease:'outQuad',
      onComplete: () => {
        if (active.get(element) === animation) {
          animation.revert();
          active.delete(element);
        }
      },
    });
    active.set(element, animation);
  }
  function reveal(element) {
    if (!element.hidden) play(element, {opacity:[0,1], translateY:[6,0]}, 220);
  }
  document.addEventListener('pointerover', event => {
    const button = event.target.closest('button:not(:disabled)');
    if (button && !button.contains(event.relatedTarget)) play(button,{scale:[1,1.035]},120);
  });
  document.addEventListener('pointerout', event => {
    const button = event.target.closest('button');
    if (button && !button.contains(event.relatedTarget)) stop(button);
  });
  document.addEventListener('pointerdown', event => {
    const button = event.target.closest('button:not(:disabled)');
    if (button) play(button,{scale:[0.94,1]},170);
  });
  document.addEventListener('focusin', event => {
    if (event.target.matches('input,select,textarea')) play(event.target,{opacity:[0.72,1]},160);
  });
  const dialog = document.getElementById('canvasDialog');
  const card = document.getElementById('propertyCard');
  const fields = document.getElementById('propertyFields');
  const observer = new MutationObserver(records => {
    const targets = new Set();
    for (const record of records) {
      if (record.type === 'attributes') {
        if (record.target === dialog && dialog.open) targets.add(dialog);
        if (record.target === card && !card.hidden) targets.add(card);
        continue;
      }
      if (record.target === fields) {
        for (const element of fields.children) targets.add(element);
      }
      const status = record.target.parentElement?.closest('output') || record.target.closest?.('output');
      if (status?.textContent.trim()) targets.add(status);
    }
    for (const target of targets) reveal(target);
    for (const element of active.keys()) if (!element.isConnected) stop(element);
  });
  observer.observe(dialog,{attributes:true,attributeFilter:['open']});
  observer.observe(card,{attributes:true,attributeFilter:['hidden']});
  observer.observe(fields,{childList:true});
  for (const output of document.querySelectorAll('output')) observer.observe(output,{childList:true,subtree:true,characterData:true});
  function reset() { for (const element of active.keys()) stop(element); }
  function syncPreference() {
    reset();
    if (window.__TAURI__) window.__TAURI__.core.invoke('set_reduced_motion', { reduced:preference.matches }).catch(console.error);
  }
  preference.addEventListener('change',syncPreference);
  if (window.__TAURI__) syncPreference();
  document.addEventListener('visibilitychange',reset);
  window.addEventListener('pagehide',() => { reset(); observer.disconnect(); },{once:true});
  const sections = [...document.querySelectorAll('main > header, main > section, main > .actions')];
  if (!preference.matches) {
    sections.forEach((element,index) => {
      // Short stagger makes panel structure readable without delaying interaction.
      play(element,{opacity:[0,1],translateY:[8,0],delay:stagger(24)(element,index,sections.length)},240);
    });
  }
})();
