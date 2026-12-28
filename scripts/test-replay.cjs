// Optional Node test. Exercise the offline player, without a browser or terminal.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const crypto = require("node:crypto");
const html = fs.readFileSync(path.resolve(__dirname, "..", process.argv[2] || "evidence/terminal-replay.html"), "utf8");
const [payload,js] = [...html.matchAll(/<script[^>]*>([\s\S]*?)<\/script>/g)].map(m => m[1]);
assert.ok(html.includes("script-src 'sha256-" + crypto.createHash("sha256").update(js).digest("base64") + "'"));
const recordings = JSON.parse(payload);
assert.equal(recordings.tracks.length, 14);
assert.ok(!payload.match(/[<>&]/));
let paints = 0, next = null;
const ctx = {
  setTransform(){ paints++; }, fillRect(){},
  fillText(s,x,y,w){ assert.ok(s && x>=0 && y>=0 && w>0); },
};
function node(tagName) {
  return {
    tagName, children:[], value:"1", textContent:"",
    addEventListener(ev,handler){ this[ev] = handler; },
    append(...items){ this.children.push(...items); },
    replaceChildren(){ this.children.length=0; },
    setAttribute(name,value){this[name]=value;},
    getAttribute(name){return this[name];},
    getContext(){ return ctx; },
  };
}
const nodes = Object.fromEntries([...html.matchAll(/<(\w+)[^>]* id="(\w+)"/g)].map(([,tag,id])=>[id,node(tag.toUpperCase())]));
nodes.data.textContent = payload;
const window = node("window");
window.devicePixelRatio = 1.25;
vm.runInNewContext(js,{
  document:{ getElementById:id=>nodes[id], createElement:node },
  window,
  requestAnimationFrame(fn){next=fn;return 1;},
  cancelAnimationFrame(){next=null;},
  performance:{ now:()=>0 },
});
assert.match(nodes.text.textContent,/已选 2 项/);
assert.match(nodes.text.textContent,/\[x\]   打印机.cat/);
assert.match(nodes.text.textContent,/\[x\]   打印机.inf/);
if (recordings.desktop.length) {
  assert.equal(recordings.desktop.length,22);
  assert.equal(nodes.view.children.length,22);
  assert.ok(nodes.desktop.hidden && !nodes.pair.hidden);
  const lookup = id => recordings.desktop.find(p => p.id === id);
  const isShot = (id,width="800") => {
    assert.equal(nodes.view.value,id);
    assert.equal(nodes.logical.value,width);
    // Never print pixels into errors or logs.
    assert.ok(nodes.reference.src === "data:image/png;base64,"+lookup(id)[width],id+" "+width);
  };
  for (const shot of recordings.desktop) {
    for (const width of ["800","1000"]) {
      const png=Buffer.from(shot[width],"base64");
      assert.equal(png.toString("hex",0,8),"89504e470d0a1a0a");
      assert.equal(Math.round(png.readUInt32BE(16)/png.readUInt32BE(20)*100),width==="800"?154:152);
    }
  }
  nodes.pair.click();
  assert.equal(nodes.pair["aria-pressed"],"true");
  assert.ok(!nodes.desktop.hidden && nodes.follow.checked);
  isShot("folder");
  function go(name) {
    const number=recordings.tracks[0].marks.findIndex(m=>m[0]===name);
    assert.ok(number>=0,name);
    nodes.marks.children[number].click();
  }
  go("核对提取范围");
  isShot("extract");
  nodes.logical.value="1000";
  nodes.logical.change();
  isShot("extract","1000");
  nodes.zoom.click();
  assert.equal(nodes.imageArea["data-zoom"],"true");
  nodes.zoom.click();
  assert.equal(nodes.imageArea["data-zoom"],"false");
  for (const shot of recordings.desktop) {
    nodes.view.value=shot.id;
    nodes.view.change();
    assert.equal(nodes.follow.checked,false);
    isShot(shot.id,"1000");
    go("选中 CAT 和 INF");
    isShot(shot.id,"1000");
  }
  nodes.follow.checked=true;
  nodes.follow.change();
  isShot("folder","1000");
  for (const [chapter,shot] of [
    ["新建压缩包","add"], ["压缩包信息","info"], ["纯文本预览","preview"],
    ["核对删除清单","delete"], ["7z 参数","seven"], ["暂停后进度","progress"],
    ["同名冲突","conflict"]
  ]) {
    go(chapter);
    isShot(shot,"1000");
    assert.equal(nodes.relation.textContent,"按操作匹配");
    if (shot === "seven") assert.match(nodes.text.textContent,/字典上限(.|\n)+分卷大小/);
  }
  nodes.pair.click();
  assert.ok(nodes.desktop.hidden);
  console.log("Matched 9 workflow states. Manual switching, zoom and 44 checked desktop frames OK.");
} else {
  assert.ok(nodes.pair.hidden && nodes.desktop.hidden);
}
for(const [i,track] of recordings.tracks.entries()){
  nodes.track.value=String(i);
  nodes.track.change();
  assert.equal(nodes.marks.children.length,track.marks.length);
  for(const [j,button] of nodes.marks.children.entries()){
    button.click();
    const frame = track.frames[track.marks[j][1]];
    assert.equal(nodes.position.value,String(frame[0]));
    assert.equal(nodes.screen.width, Math.round(frame[1]*10*1.25));
    assert.equal(nodes.screen.height, Math.round(frame[2]*22*1.25));
    assert.equal(nodes.text.textContent.split("\n").length,frame[2]);
  }
  nodes.position.value="0";
  nodes.position.input();
  assert.ok(nodes.prev.disabled);
  nodes.next.click();
  assert.equal(nodes.position.value,String(track.frames[1][0]));
  nodes.prev.click();
  nodes.play.click();
  next(track.duration+10);
  assert.ok(nodes.next.disabled);
  assert.equal(nodes.play.textContent,"播放");
  nodes.play.click();
  nodes.play.click();
  assert.equal(next,null);
}
console.log("OK", recordings.run, recordings.tracks.length, "recordings,", paints, "repaints");
