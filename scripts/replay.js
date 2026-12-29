"use strict";
(() => {
  const el = id => document.getElementById(id);
  const data = JSON.parse(el("data").textContent);
  const track = el("track"), canvas = el("screen"), ctx = canvas.getContext("2d");
  const range = el("position"), play = el("play"), marks = el("marks");
  const font = '16px Consolas, "Microsoft YaHei UI", "Yu Gothic UI", monospace';
  const format = ms => {
    const pad = x => String(Math.floor(x)).padStart(2,"0");
    return pad(ms/60000) + ":" + pad((ms/1000)%60) + "." + pad((ms/10)%100);
  };
  let item, timer = null, last, chapter, buttons, index = -1, pos = 0;
  // The desktop samples are separate renderer runs. Pair by operating
  // context only. Never generate or modify pixels from either application.
  const shots = data.desktop;
  const board = el("comparison"), paired = el("pair"), panel = el("desktop");
  const follow = el("follow"), choice = el("view"), size = el("logical");
  const image = el("reference");
  function suggested(text) {
    const title = text.split("\n").find(line => line.includes("×"))?.trim() || "";
    if (title.startsWith("字典、分卷与密码"))
      return text.includes("7z  ·  LZMA2") ? "seven" : "advanced";
    if (title.startsWith("添加到新压缩包"))
      return text.includes("目标已存在") ? "retry" : "add";
    for (const [label, key] of [
      ["解压到 ", "extract"], ["压缩包信息","info"], ["文件冲突","conflict"],
      ["确认覆盖","overwrite"], ["从压缩包移除","delete"],
      ["查找名称","search"], ["纯文本 ·","preview"], ["任务进度","progress"],
      ["任务列表","tasks"], ["任务记录","task-record"], ["地址历史","history"],
      ["操作与快捷键","help"], ["设置 ·","settings"], ["显示与排序","layout"]
    ]) {
      if (title.startsWith(label) && !title.startsWith("解压到 ·")) return key;
    }
    if (title) return "";
    if (text.includes("关闭菜单"))
      return (text.includes("打开或预览") || text.includes("进入或预览")) && text.includes("反选") ? "menu" : "";
    if (text.includes("\\Drivers\\x64") && text.includes("打印机.cat") &&
        text.includes("打印机.inf")) return "folder";
    if (text.includes("Taba") && text.includes("已选") && !text.includes("»")) return "main";
    return "";
  }
  let activePicture = "";
  function picture() {
    if (panel.hidden || !shots.length) return;
    const match = follow.checked && suggested(el("text").textContent);
    if (match) choice.value = match;
    const shot = shots.find(p => p.id === choice.value);
    const width = size.value;
    const key = shot.id + "-" + width;
    el("relation").textContent = !follow.checked ? "手动对照" :
      match ? "按操作匹配" : "此帧无对应图，保留上一张";
    if (activePicture !== key) {
      image.alt = "GPUI 桌面离屏渲染图 · " + shot.title + " · " + width + " 逻辑像素宽";
      image.src = "data:image/png;base64," + shot[width];
      activePicture = key;
    }
  }
  function togglePair() {
    pause();
    panel.hidden = !panel.hidden;
    paired.setAttribute("aria-pressed",String(!panel.hidden));
    board.setAttribute("data-paired",String(!panel.hidden));
    paired.textContent = panel.hidden ? "对照桌面" : "只看终端";
    picture();
  }
  panel.hidden = true;
  paired.hidden = !shots.length;
  follow.checked = true;
  shots.forEach(shot => {
    const opt = document.createElement("option");
    opt.value = shot.id;
    opt.textContent = shot.title;
    choice.append(opt);
  });
  choice.value = "folder";
  size.value = "800";
  paired.addEventListener("click",togglePair);
  choice.addEventListener("change",() => { follow.checked=false; picture(); });
  follow.addEventListener("change",picture);
  size.addEventListener("change",picture);
  el("zoom").addEventListener("click",() => {
    const zoomed = el("zoom").getAttribute("aria-pressed") !== "true";
    el("zoom").setAttribute("aria-pressed",String(zoomed));
    el("imageArea").setAttribute("data-zoom", String(zoomed));
    el("zoom").textContent = zoomed ? "适应宽度" : "原图尺寸";
  });
  function paint(frame) {
    const [,w,h,cx,cy,rowIds] = frame;
    const scale = Math.max(1, Math.min(window.devicePixelRatio || 1, 2));
    const W = 10, H = 22;
    canvas.width = Math.round(w*W*scale);
    canvas.height = Math.round(h*H*scale);
    ctx.setTransform(scale,0,0,scale,0,0);
    ctx.textBaseline = "middle";
    let lines = [];
    rowIds.forEach((rowId,y) => {
      let x = 0, line = "";
      const glyphs = data.rows[rowId].map(key => data.cells[key]);
      for (const [,width,,bg] of glyphs) {
        ctx.fillStyle = "#" + bg;
        ctx.fillRect(x*W,y*H,width*W+.25,H+.25);
        x += width;
      }
      x = 0;
      for (const [text,width,fg,,bold] of glyphs) {
        if (text !== " ") {
          ctx.font = (bold ? "bold " : "") + font;
          ctx.fillStyle = "#" + fg;
          ctx.fillText(text,x*W,y*H+H/2+1,width*W);
        }
        x += width;
        line += text;
      }
      lines.push(line);
    });
    if (cx >= 0 && cx < w) {
      ctx.fillStyle = "#ffde76";
      ctx.fillRect(cx*W,cy*H+H-3,W,2);
    }
    el("text").textContent = lines.join("\n");
    picture();
    el("size").textContent = w+" × "+h+"　"+(index+1)+" / "+item.frames.length+" 帧";
  }
  function seek(ms) {
    pos = Math.max(0,Math.min(ms,item.duration));
    range.value = String(Math.floor(pos));
    range.setAttribute("aria-valuetext",format(pos));
    el("clock").textContent = format(pos)+" / "+format(item.duration);
    let n = 0;
    while (n+1 < item.frames.length && item.frames[n+1][0] <= pos) n++;
    if (n === index) return;
    index = n;
    paint(item.frames[index]);
    el("prev").disabled = n === 0;
    el("next").disabled = n+1 === item.frames.length;
    let mark = -1;
    item.marks.forEach((entry,i) => { if (entry[1] <= n) mark = i; });
    if (chapter !== mark) {
      chapter = mark;
      buttons.forEach((btn,i) => btn.setAttribute("aria-current",i === mark ? "true" : "false"));
    }
  }
  function pause() {
    if (timer !== null) cancelAnimationFrame(timer);
    timer = null;
    play.textContent = "播放";
  }
  function tick(now) {
    seek(pos + (now-last)*Number(el("rate").value));
    last = now;
    if (pos >= item.duration) pause();
    else timer = requestAnimationFrame(tick);
  }
  function startPause() {
    if (timer !== null) return pause();
    if (pos >= item.duration) seek(0);
    play.textContent = "暂停";
    last = performance.now();
    timer = requestAnimationFrame(tick);
  }
  function jump(i) {
    pause();
    const frame = item.frames[Math.min(item.frames.length-1,Math.max(i,0))];
    seek(frame[0]);
  }
  function selectTrack(first) {
    pause();
    item = data.tracks[Number(track.value)];
    range.max = String(item.duration);
    index = -1;
    chapter = undefined;
    marks.replaceChildren();
    buttons = item.marks.map(([name,idx]) => {
      const btn = document.createElement("button");
      const stamp = document.createElement("time");
      stamp.textContent = format(item.frames[idx][0]);
      btn.append(stamp,name);
      btn.addEventListener("click",() => jump(idx));
      marks.append(btn);
      return btn;
    });
    marks.scrollTop = 0;
    const initial = first && item.marks.find(mark => mark[0] === "选中 CAT 和 INF");
    if (initial) jump(initial[1]); else seek(0);
  }
  el("source").textContent = "Windows ConPTY　·　验收 "+data.run;
  el("checksum").textContent = "ZIP SHA-256　"+data.zip;
  data.tracks.forEach(({title},i) => {
    const opt = document.createElement("option");
    opt.value = String(i);
    opt.textContent = title;
    track.append(opt);
  });
  track.value = "0";
  track.addEventListener("change",() => selectTrack(false));
  range.addEventListener("input",() => { pause(); seek(Number(range.value)); });
  play.addEventListener("click",startPause);
  el("prev").addEventListener("click",() => jump(index-1));
  el("next").addEventListener("click",() => jump(index+1));
  window.addEventListener("keydown",event => {
    if (event.target.id === "imageArea" || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey ||
        ["INPUT","SELECT","SUMMARY","PRE"].includes(event.target.tagName)) return;
    if (event.key === "ArrowLeft") jump(index-1);
    else if (event.key === "ArrowRight") jump(index+1);
    else if (event.key === " " && !event.repeat && event.target.tagName !== "BUTTON") startPause();
    else return;
    event.preventDefault();
  });
  window.addEventListener("resize",() => paint(item.frames[index]));
  selectTrack(true);
  if (shots.length && window.location?.hash === "#compare") togglePair();
})();
