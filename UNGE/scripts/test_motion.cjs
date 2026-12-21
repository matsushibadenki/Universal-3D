const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const animations = [];
const listeners = {};
const outputs = [];
let reduced = false;
class Observer {
  constructor(callback) { this.callback = callback; Observer.all.push(this); }
  observe() {}
  disconnect() {}
}
Observer.all = [];
const element = () => ({isConnected:true,hidden:false,children:[],matches:()=>false});
const nodes = Object.fromEntries(['canvasDialog','propertyCard','propertyFields'].map(id=>[id,element()]));
const context = {
  window:{anime:{animate:(target,options)=>{const a={revert(){a.reverted=true}};animations.push({target,options,a});return a},stagger:()=>()=>0},addEventListener(){}},
  matchMedia:()=>({get matches(){return reduced},addEventListener:(name,cb)=>listeners.preference=cb}),
  document:{hidden:false,getElementById:id=>nodes[id],querySelectorAll:selector=>selector==='output'?outputs:[],addEventListener:(name,cb)=>listeners[name]=cb},
  MutationObserver:Observer, Map, Set,
};
vm.runInNewContext(fs.readFileSync('examples/tauri-host/ui/motion.js','utf8'),context);
const button=element();button.contains=()=>false;
listeners.pointerdown({target:{closest:()=>button}});
assert.equal(animations.length,1);
listeners.pointerdown({target:{closest:()=>button}});
assert.equal(animations[0].a.reverted,true);
reduced=true;listeners.preference();
assert.equal(animations[1].a.reverted,true);
listeners.pointerdown({target:{closest:()=>button}});
assert.equal(animations.length,2);
reduced=false;
nodes.canvasDialog.open=true;
Observer.all[0].callback([{type:'attributes',target:nodes.canvasDialog}]);
assert.equal(animations.length,3);
context.document.hidden=true;listeners.visibilitychange();
assert.equal(animations[2].a.reverted,true);
console.log('Motion replacement, reduced motion, dialog opening and background cleanup passed.');
