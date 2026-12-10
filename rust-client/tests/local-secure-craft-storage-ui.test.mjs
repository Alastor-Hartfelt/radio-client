import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {test} from 'node:test';
import vm from 'node:vm';

const source=readFileSync(new URL('../local-secure-craft-storage.js',import.meta.url),'utf8')
  .replace('import("./pkg/radio_rust_web.js")','testImport()');
const tick=()=>new Promise(resolve=>setImmediate(resolve));

test('only a trusted click on an owned ready storage control can request one write',async()=>{
  const observers=new Map(), handlers=new Map(), body={};
  let calls=0, closes=0, joins=0, reject;
  const document={body, activeElement:body,getElementById:id=>nodes[id]};
  const nodes=Object.fromEntries(['local-join','local-session-status','status','game','local-store','local-store-status','local-close-crafting','fixture-craft'].map(id=>[id,{
    id,disabled:true,dataset:{},textContent:'',
    addEventListener(type,fn){handlers.set(id+':'+type,fn);},
    focus(){document.activeElement=this;},
  }]));
  const join=nodes['local-join'],store=nodes['local-store'],storage=nodes['local-store-status'],close=nodes['local-close-crafting'];
  const route='https://127.0.0.1:30290/local-secure-craft-storage.html';
  vm.runInNewContext(source,{
    location:{href:route},globalThis:{isSecureContext:true},document,
    MutationObserver:class{
      constructor(fn){this.fn=fn;this.nodes=[];}
      observe(node){this.nodes.push(node);observers.set(node,this.fn);}
      disconnect(){for(const node of this.nodes)observers.delete(node);}
    },
    testImport:async()=>({default:async()=>{},probe_eagler_local_secure_craft_storage(event){
      assert.ok(event.isTrusted && event.currentTarget===join && !join.disabled);
      ++joins;
      return {done:new Promise((_,fail)=>{reject=fail;}),store(event){
        assert.ok(event.isTrusted && event.currentTarget===store && !store.disabled);
        ++calls;return true;
      },closeMenu(event){
        assert.ok(event.isTrusted && event.currentTarget===close && !close.disabled);
        ++closes;return true;
      }};
    }}),
  });
  const click=(node,trusted)=>handlers.get(node.id+':click')({isTrusted:trusted,currentTarget:node});
  const set=(state)=>{storage.dataset.nativeState=state;observers.get(storage)?.();};
  await tick();
  assert.equal(join.disabled,false);
  set('ready');
  assert.equal(store.disabled,true);
  click(store,true);
  assert.equal(calls,0);
  set('waiting');
  const session=click(join,true);
  assert.equal(joins,1);
  assert.equal(store.disabled,true);
  click(store,true);
  set('ready');
  assert.equal(store.disabled,false);
  click(store,false);
  assert.equal(calls,0);
  click(store,true);
  assert.equal(calls,1);
  assert.equal(store.disabled,true);
  assert.equal(nodes['fixture-craft'].hidden,true);
  assert.match(storage.textContent,/Waiting for the server/);
  set('ready');
  click(store,true);
  assert.equal(calls,1);
  set('confirmed');
  assert.match(storage.textContent,/four planks in inventory and an empty cursor/);
  assert.equal(close.disabled,true);
  storage.dataset.nativeClose='ready';
  set('confirmed');
  assert.equal(close.disabled,false);
  click(close,false);
  assert.equal(closes,0);
  click(close,true);
  assert.equal(closes,1);
  assert.equal(close.disabled,true);
  assert.match(storage.textContent,/Waiting for the server/);
  click(close,true);
  assert.equal(closes,1);
  set('closed');
  assert.match(storage.textContent,/server closed the crafting menu/);
  set('unavailable');
  reject(Error('test closed'));
  await session;
  assert.equal(store.disabled,true);
  assert.equal(joins,1);
});
