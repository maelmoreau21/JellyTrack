import{t as e}from"./R788qrqa.js";var t={"chart.min":()=>e(()=>import(`./DCGniZLn.js`),[],import.meta.url),profile:()=>e(()=>import(`./Bg0mD0SI.js`),[],import.meta.url),settings:()=>e(()=>import(`./DnWxodGF.js`),[],import.meta.url),admin:()=>e(()=>import(`./JPNg-Vzp.js`),[],import.meta.url),history:()=>e(()=>import(`./D0WKiJTC.js`),[],import.meta.url),"media-recovery":()=>e(()=>import(`./DvJqwQbs.js`),[],import.meta.url),users:async()=>{Object.assign(window,{UsersUI:{render:window.JellyTrackUI.users}})},accounts:async()=>{Object.assign(window,{AccountsUI:{render:window.JellyTrackUI.accounts}})},"about-recovery":async()=>{Object.assign(window,{JellyTrackAbout:{render:window.JellyTrackUI.about}})}},n=new Map;function r(e){if(!n.has(e)){let r=t[e];if(!r)return Promise.reject(Error(`Module de page inconnu : `+e));n.set(e,r().catch(t=>{throw n.delete(e),t}))}return n.get(e)}function i({State:e,I18n:t}){let n={escapeHtml(e){return e==null?``:String(e).replace(/&/g,`&amp;`).replace(/</g,`&lt;`).replace(/>/g,`&gt;`).replace(/"/g,`&quot;`).replace(/'/g,`&#039;`)},formatSeconds(e){if(!e||e<=0)return`0 min`;let t=Math.round(e),n=Math.floor(t/3600),r=Math.floor(t%3600/60);return n>0?`${n}h ${r>0?r+`m`:``}`:`${r} min`},formatMs(e){return n.formatSeconds((e||0)/1e3)},formatDate(t){if(!t)return`-`;try{let n=new Date(t);return isNaN(n.getTime())?t:n.toLocaleDateString(e.locale,{year:`numeric`,month:`short`,day:`numeric`})}catch{return t}},formatDateTime(t){if(!t)return`-`;try{let n=new Date(t);return isNaN(n.getTime())?t:n.toLocaleString(e.locale,{year:`numeric`,month:`short`,day:`numeric`,hour:`2-digit`,minute:`2-digit`})}catch{return t}},weekdays(t=`short`){let n=new Intl.DateTimeFormat(e.locale,{weekday:t,timeZone:`UTC`});return Array.from({length:7},(e,t)=>n.format(Date.UTC(2023,0,1+t)))},months(){let t=new Intl.DateTimeFormat(e.locale,{month:`short`,timeZone:`UTC`});return Array.from({length:12},(e,n)=>t.format(Date.UTC(2023,n,1)))},formatNumber(t){return t==null?`0`:new Intl.NumberFormat(e.locale).format(t)},timeAgo(n){if(!n)return``;try{let r=new Date(n),i=Date.now()-r.getTime(),a=Math.floor(i/6e4);if(a<1)return t.t(`ui.justNow`);if(a<60)return`${a} min`;let o=Math.floor(a/60);if(o<24)return`${o}h`;let s=Math.floor(o/24);return new Intl.NumberFormat(e.locale,{style:`unit`,unit:`day`,unitDisplay:`narrow`}).format(s)}catch{return``}}};return n}var a={show(e,t=`info`,n=3500){let r=document.getElementById(`toast-container`);if(!r)return;let i=document.createElement(`div`);i.className=`toast toast-${t}`,i.textContent=e,r.appendChild(i),setTimeout(()=>{i.style.opacity=`0`,i.style.transform=`translateY(10px)`,setTimeout(()=>i.remove(),250)},n)},success(e){this.show(e,`success`)},error(e){this.show(e,`error`,4500)},info(e){this.show(e,`info`)}};function o(e){return{activeCleanup:null,showAction({title:t,bodyHtml:n,confirmText:r=e.t(`ui.confirm`),cancelText:i=e.t(`ui.cancel`),onConfirm:o}){this.closeAction();let s=document.activeElement,c=document.getElementById(`action-modal`),l=document.getElementById(`action-modal-title`),u=document.getElementById(`action-modal-body`),d=document.getElementById(`action-modal-confirm`),f=document.getElementById(`action-modal-cancel`),p=document.getElementById(`action-modal-close`);l.textContent=t,u.innerHTML=n,d.textContent=r,f.textContent=i;let m=()=>{c.classList.remove(`open`),c.removeEventListener(`click`,h),document.removeEventListener(`keydown`,g),this.activeCleanup=null,d.disabled=!1,d.replaceWith(d.cloneNode(!0)),f.replaceWith(f.cloneNode(!0)),p.replaceWith(p.cloneNode(!0)),s?.isConnected&&s.focus()},h=e=>{e.target===c&&m()},g=e=>{if(e.key===`Escape`&&(e.preventDefault(),e.stopPropagation(),m()),e.key!==`Tab`)return;let t=[...c.querySelectorAll(`button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex="0"]`)].filter(e=>e.getClientRects().length),n=t[0],r=t.at(-1);n&&(e.shiftKey&&(document.activeElement===n||!c.contains(document.activeElement))?(e.preventDefault(),r.focus()):e.shiftKey||document.activeElement!==r&&c.contains(document.activeElement)||(e.preventDefault(),n.focus()))};this.activeCleanup=m,document.getElementById(`action-modal-cancel`).onclick=m,document.getElementById(`action-modal-close`).onclick=m,document.getElementById(`action-modal-confirm`).onclick=async()=>{if(!d.disabled){d.disabled=!0;try{if(o&&await o()===!1)return;this.activeCleanup===m&&m()}catch(e){a.error(e.message)}finally{d.isConnected&&(d.disabled=!1)}}},c.classList.add(`open`),c.addEventListener(`click`,h),document.addEventListener(`keydown`,g),(u.querySelector(`input, textarea, select`)||f).focus()},closeAction(){if(this.activeCleanup){this.activeCleanup();return}let e=document.getElementById(`action-modal`);e&&e.classList.remove(`open`)}}}function s(e){let t={instances:{},destroy(e){if(this.instances[e]){try{this.instances[e].destroy()}catch{}delete this.instances[e]}let t=document.getElementById(e);if(t){t.style.display=``;let e=t.parentElement;if(e){let t=e.querySelector(`.chart-empty-state`);t&&(t.style.display=`none`)}}},showEmpty(t,n=e.t(`ui.noDataAvailable`)){this.destroy(t);let r=document.getElementById(t);if(!r)return;let i=r.parentElement;if(!i)return;let a=i.querySelector(`.chart-empty-state`);a||(a=document.createElement(`div`),a.className=`chart-empty-state`,i.appendChild(a)),a.innerHTML=`
        <svg class="chart-empty-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75">
          <path d="M3 3v18h18" /><path d="M18 17V9" /><path d="M13 17V5" /><path d="M8 17v-3" />
        </svg>
        <span>${n}</span>
      `,r.style.display=`none`,a.style.display=`flex`},getThemeColors(){let e=document.documentElement.classList.contains(`dark`);return{text:e?`#94A3B8`:`#64748B`,grid:e?`rgba(148, 163, 184, 0.12)`:`rgba(15, 23, 42, 0.08)`,tooltipBg:e?`#0F172A`:`#FFFFFF`,tooltipTitle:e?`#F1F5F9`:`#0F172A`,tooltipText:e?`#94A3B8`:`#64748B`,tooltipBorder:e?`rgba(34, 211, 238, 0.3)`:`rgba(79, 70, 229, 0.25)`,primary:e?`#22D3EE`:`#4F46E5`,primaryGlow:e?`rgba(34, 211, 238, 0.2)`:`rgba(79, 70, 229, 0.15)`,secondary:e?`#A855F7`:`#7C3AED`}},buildTooltipOptions(e,t={},n={}){let r={labelColor(t){let n=t.dataset||{},r=Array.isArray(n.backgroundColor)?n.backgroundColor[t.dataIndex]:n.backgroundColor,i=Array.isArray(n.borderColor)?n.borderColor[t.dataIndex]:n.borderColor,a=i&&i!==`transparent`?i:r&&r!==`transparent`?r:e.primary;return{borderColor:a,backgroundColor:a,borderWidth:0,borderRadius:4}},...t};return{backgroundColor:e.tooltipBg,titleColor:e.tooltipTitle,bodyColor:e.tooltipText,borderColor:e.tooltipBorder,borderWidth:1,cornerRadius:8,padding:10,titleMarginBottom:6,bodySpacing:5,boxWidth:8,boxHeight:8,boxPadding:6,usePointStyle:!0,callbacks:r,...n}},formatCompactHours(e){let t=Number(e);if(!Number.isFinite(t)||t===0)return`0h`;let n=Math.abs(t),r=t<0?`-`:``;return n<1/60?`${r}${Math.max(1,Math.round(n*3600))}s`:n<1?`${r}${Math.round(n*60)}m`:n<10?`${r}${n.toFixed(1).replace(/\.0$/,``)}h`:`${r}${Math.round(n)}h`},renderLine(e,t,n,r=`Lectures`,i=null){this.destroy(e);let a=document.getElementById(e);if(!a||!window.Chart)return;let o=this.getThemeColors(),s=i||o.primary;this.instances[e]=new Chart(a,{type:`line`,data:{labels:t,datasets:[{label:r,data:n,borderColor:s,backgroundColor:s+`22`,fill:!0,tension:.35,borderWidth:2.5,pointRadius:3,pointHoverRadius:6}]},options:{responsive:!0,maintainAspectRatio:!1,plugins:{legend:{display:!1},tooltip:this.buildTooltipOptions(o,{},{displayColors:!1})},scales:{x:{grid:{color:o.grid},ticks:{color:o.text,font:{size:11}}},y:{grid:{color:o.grid},ticks:{color:o.text,font:{size:11},precision:0},beginAtZero:!0}}}})},renderMultiLine(e,n,r,i={}){this.destroy(e);let a=document.getElementById(e);if(!a||!window.Chart)return;let o=this.getThemeColors(),s=r.map(e=>({label:e.label,data:e.data,borderColor:e.color,backgroundColor:e.fill?e.color+`22`:`transparent`,fill:!!e.fill,tension:.35,borderWidth:2.2,pointRadius:2,pointHoverRadius:5,yAxisID:e.yAxisID||`y`}));this.instances[e]=new Chart(a,{type:`line`,data:{labels:n,datasets:s},options:{responsive:!0,maintainAspectRatio:!1,interaction:{mode:`index`,intersect:!1},plugins:{legend:{display:i.showLegend!==!1,position:`top`,align:`end`,labels:{color:o.text,font:{size:11,weight:`500`},boxWidth:12,boxHeight:12,usePointStyle:!0}},tooltip:this.buildTooltipOptions(o,i.tooltipCallbacks||(i.isHours?{label:e=>`${e.dataset.label}: ${t.formatCompactHours(e.parsed.y)}`}:{}))},scales:{x:{grid:{color:o.grid},ticks:{color:o.text,font:{size:10},maxRotation:0,autoSkip:!0}},y:{grid:{color:o.grid},ticks:{color:o.text,font:{size:10},callback:i.isHours?e=>t.formatCompactHours(e):e=>e},beginAtZero:!0}}}})},renderBar(e,t,n,r={}){this.destroy(e);let i=document.getElementById(e);if(!i||!window.Chart)return;let a=this.getThemeColors(),o=r.backgroundColors||a.primary;this.instances[e]=new Chart(i,{type:`bar`,data:{labels:t,datasets:[{label:r.label||`Sessions`,data:n,backgroundColor:o,borderRadius:4}]},options:{responsive:!0,maintainAspectRatio:!1,onClick:r.onClick?(e,i)=>{if(i&&i.length>0){let e=i[0].index;r.onClick(e,t[e],n[e])}}:void 0,plugins:{legend:{display:!1},tooltip:this.buildTooltipOptions(a,r.tooltipCallbacks||{},{padding:8})},scales:{x:{grid:{display:!1},ticks:{color:a.text,font:{size:10}}},y:{grid:{color:a.grid},ticks:{color:a.text,font:{size:10},precision:0,callback:r.isHours?e=>`${e}h`:e=>e},beginAtZero:!0}}}})},renderHorizontalBar(e,t,n,r={}){this.destroy(e);let i=document.getElementById(e);if(!i||!window.Chart)return;let a=this.getThemeColors();this.instances[e]=new Chart(i,{type:`bar`,data:{labels:t,datasets:[{label:r.label||`Valeur`,data:n,backgroundColor:r.backgroundColors||a.primary,borderRadius:4}]},options:{indexAxis:`y`,responsive:!0,maintainAspectRatio:!1,onClick:r.onClick?(e,n)=>{if(!n?.length)return;let i=n[0];r.onClick(i.index,t[i.index],i.datasetIndex)}:void 0,plugins:{legend:{display:!1},tooltip:this.buildTooltipOptions(a,r.tooltipCallbacks||{},{padding:8})},scales:{x:{grid:{color:a.grid},ticks:{color:a.text,font:{size:10},precision:0},beginAtZero:!0},y:{grid:{display:!1},ticks:{color:a.text,font:{size:11,weight:`600`}}}}}})},renderDoughnut(e,n,r,i={}){this.destroy(e);let a=document.getElementById(e);if(!a||!window.Chart)return;let o=this.getThemeColors(),s=[`#38BDF8`,`#22C55E`,`#F59E0B`,`#A855F7`,`#EC4899`,`#6366F1`];this.instances[e]=new Chart(a,{type:`doughnut`,data:{labels:n,datasets:[{data:r,backgroundColor:i.colors||s,borderWidth:0}]},options:{responsive:!0,maintainAspectRatio:!1,cutout:i.cutout||`68%`,onClick:i.onClick?(e,t)=>{if(t&&t.length>0){let e=t[0].index;i.onClick(e,n[e],r[e])}}:void 0,plugins:{legend:{display:i.showLegend!==!1,position:i.legendPosition||`bottom`,labels:{color:o.text,font:{size:11,weight:`500`},boxWidth:10,boxHeight:10,usePointStyle:!0}},tooltip:this.buildTooltipOptions(o,i.tooltipCallbacks||{label:e=>{let n=e.parsed,r=e.dataset.data.reduce((e,t)=>e+Number(t||0),0),a=r>0?Math.round(n/r*100):0;return`${e.label}: ${i.isHours?t.formatCompactHours(n):n} (${a}%)`}})}}})},renderStackedArea(e,t,n,r={}){this.destroy(e);let i=document.getElementById(e);if(!i||!window.Chart)return;let a=this.getThemeColors();this.instances[e]=new Chart(i,{type:`line`,data:{labels:t,datasets:n.map(e=>({label:e.label,data:e.data,borderColor:e.color,backgroundColor:e.color+`44`,fill:!0,tension:.3,borderWidth:2,pointRadius:0,pointHoverRadius:4}))},options:{responsive:!0,maintainAspectRatio:!1,interaction:{mode:`index`,intersect:!1},plugins:{legend:{position:`top`,align:`end`,labels:{color:a.text,font:{size:11},boxWidth:10,usePointStyle:!0}},tooltip:this.buildTooltipOptions(a,{},{padding:8})},scales:{x:{grid:{color:a.grid},ticks:{color:a.text,font:{size:10}}},y:{stacked:!0,grid:{color:a.grid},ticks:{color:a.text,font:{size:10},precision:0},beginAtZero:!0}}}})},renderArea(e,n,r,i={}){this.destroy(e);let a=document.getElementById(e);if(!a||!window.Chart)return;let o=this.getThemeColors(),s=i.color||o.primary;this.instances[e]=new Chart(a,{type:`line`,data:{labels:n,datasets:[{label:i.label||`Valeur`,data:r,borderColor:s,backgroundColor:s+`33`,fill:!0,tension:.35,borderWidth:2,pointRadius:2,pointHoverRadius:5}]},options:{responsive:!0,maintainAspectRatio:!1,onClick:i.onClick?(e,t)=>{if(!t?.length)return;let r=t[0];i.onClick(r.index,n[r.index],r.datasetIndex)}:void 0,plugins:{legend:{display:!1},tooltip:this.buildTooltipOptions(o,i.tooltipCallbacks||(i.isHours?{label:e=>`${e.dataset.label}: ${t.formatCompactHours(e.parsed.y)}`}:{}),{padding:8})},scales:{x:{grid:{color:o.grid},ticks:{color:o.text,font:{size:10}}},y:{grid:{color:o.grid},ticks:{color:o.text,font:{size:10},precision:0,callback:i.isHours?e=>`${e}h`:e=>e},beginAtZero:!0}}}})},renderStackedBar(e,n,r,i={}){this.destroy(e);let a=document.getElementById(e);if(!a||!window.Chart)return;let o=this.getThemeColors();this.instances[e]=new Chart(a,{type:`bar`,data:{labels:n,datasets:r.map(e=>({label:e.label,data:e.data,backgroundColor:e.color,borderRadius:i.borderRadius||2,stack:`stack0`}))},options:{responsive:!0,maintainAspectRatio:!1,onClick:i.onClick?(e,t)=>{if(!t?.length)return;let r=t[0];i.onClick(r.index,n[r.index],r.datasetIndex)}:void 0,interaction:{mode:`index`,intersect:!1},plugins:{legend:{display:i.showLegend!==!1,position:`top`,align:`end`,labels:{color:o.text,font:{size:11},boxWidth:10,usePointStyle:!0}},tooltip:this.buildTooltipOptions(o,i.tooltipCallbacks||(i.isHours?{label:e=>`${e.dataset.label}: ${t.formatCompactHours(e.parsed.y)}`}:{}),{padding:8})},scales:{x:{stacked:!0,grid:{display:!1},ticks:{color:o.text,font:{size:10}}},y:{stacked:!0,grid:{color:o.grid},ticks:{color:o.text,font:{size:10},precision:0,callback:i.isHours?e=>`${e}h`:e=>e},beginAtZero:!0}}}})}};return t}function c(e,{pageSignal:t}){let{Utils:n,I18n:r,API:i}=e;return async()=>{let e=document.getElementById(`dash-predictions-container`);if(e)try{let a=await i.getJSON(`/api/predictions`);if(t.aborted)return;let o=a.trendingMedia||[],s=(a.peakPredictions||[]).slice(0,10),c=n.weekdays();if(o.length===0&&s.length===0){e.innerHTML=``;return}if(e.innerHTML=`
        <div class="dash-grid-2">
          ${o.length>0?`
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title" style="display:flex; align-items:center; gap:0.4rem;">
                    <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polyline points="23 6 13.5 15.5 8.5 10.5 1 18"/><polyline points="17 6 23 6 23 12"/></svg>
                    ${r.t(`ui.emergingTrends`)}
                  </div>
                  <div class="card-subtitle">${r.t(`dashboard.trendingMediaDesc`)||`Titres en forte accélération de visionnage`}</div>
                </div>
              </div>
              <div class="ranking-list">
                ${o.slice(0,8).map((e,t)=>`
                  <a href="/media/${encodeURIComponent(e.id||e.mediaId||e.jellyfinMediaId||``)}?serverId=${encodeURIComponent(e.serverId||``)}" data-link class="ranking-item">
                    <span class="ranking-badge">#${t+1}</span>
                    <div class="ranking-name">
                      <span style="font-weight:700;">${n.escapeHtml(e.title)}</span>
                      <div style="font-size:0.72rem; color:var(--muted-foreground);">${e.mediaSubtitle?`${n.escapeHtml(e.mediaSubtitle)} · `:``}${r.t(`ui.countPlaysThisWeek`,{count:e.currentWeekPlays||0})}</div>
                    </div>
                    <span class="badge ${e.growthPercent>0?`badge-success`:`badge-info`}" style="font-size:0.72rem;">
                      ${e.growthPercent>0?`+${Math.round(e.growthPercent*10)/10}%`:r.t(`ui.new`)}
                    </span>
                  </a>
                `).join(``)}
              </div>
            </div>
          `:``}

          ${s.length>0?`
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title" style="display:flex; align-items:center; gap:0.4rem;">
                    <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"/></svg>
                    ${r.t(`ui.expectedPeakTimes`)}
                  </div>
                  <div class="card-subtitle">${r.t(`dashboard.peakPredictionsDesc`)||`Créneaux horaires de pointe anticipés par analyse EMA`}</div>
                </div>
              </div>
              <div style="display:flex; flex-direction:column; gap:0.6rem; padding:0.5rem 0;">
                ${s.map(e=>{let t=s[0]?.predictedSessions||1,n=Math.round(e.predictedSessions/t*100),i=e.confidence>=70;return`
                    <div style="display:flex; align-items:center; gap:0.6rem; font-size:0.75rem;">
                      <span style="width:40px; font-weight:700; color:var(--muted-foreground);">${c[e.dayOfWeek]||`?`}</span>
                      <span style="width:35px; color:var(--muted-foreground);">${String(e.hour).padStart(2,`0`)}h</span>
                      <div style="flex:1; height:18px; border-radius:999px; background:rgba(148, 163, 184, 0.15); overflow:hidden; position:relative;">
                        <div style="height:100%; width:${n}%; border-radius:999px; background:${i?`#f59e0b`:`rgba(245, 158, 11, 0.5)`}; transition:width 0.4s ease;"></div>
                        <span style="position:absolute; right:8px; top:1px; font-size:0.68rem; font-weight:700;">${r.t(`ui.countStreams`,{count:Math.round(e.predictedSessions)})}</span>
                      </div>
                      <span class="badge ${i?`badge-success`:`badge-info`}" style="font-size:0.68rem; width:45px; text-align:center;">${e.confidence}%</span>
                    </div>
                  `}).join(``)}
              </div>
            </div>
          `:``}
        </div>
      `,s.length){let t=document.createElement(`p`);t.className=`card-footnote`,t.textContent=r.t(`dashboard.predictionBasis`),e.querySelectorAll(`.card`).item(e.querySelectorAll(`.card`).length-1)?.appendChild(t)}}catch{}}}function l(e,{pageSignal:t,filterParams:n,heatmapURL:r,historyURL:i}){let{State:a,Utils:o,I18n:s,API:c,Router:l,Toast:u,Modal:d,ChartHelper:f}=e,p=0;return async()=>{let e=++p;try{let m=n(),[h,g]=await Promise.all([c.getJSON(`/api/stats/granular?${m.toString()}`),c.getJSON(`/api/stats/deep?${m.toString()}`)]);if(t.aborted||e!==p)return;let _=document.getElementById(`dash-granular-container`);if(_){let e=h.heatmapData||[],t=0;e.forEach(e=>{let n=Number(e.views||e.value||e.Views||e.Value||0);n>t&&(t=n)});let n=new Map;e.forEach(e=>{let t=e.DayOfWeek==null?e.day==null?e.Day:e.day:e.DayOfWeek,r=e.Hour==null?e.hour:e.Hour,i=Number(e.views||e.value||e.Views||e.Value||0);n.set(`${t}-${r}`,i)});let p=[1,2,3,4,5,6,0].map(e=>({dow:e,name:new Intl.DateTimeFormat(a.locale,{weekday:`short`,timeZone:`UTC`}).format(new Date(Date.UTC(2023,0,1+e)))})),m=e=>{if(!e||e<=0)return`rgba(148, 163, 184, 0.1)`;let n=t>0?e/t:0;return n<=.25?`#0e4429`:n<=.5?`#006d32`:n<=.75?`#26a641`:`#39d353`},v=h.dropSegments||[],y={skipped:{label:s.t(`ui.skipped10`),color:`#ef4444`,val:0},abandoned:{label:s.t(`ui.abandoned1050`),color:`#f97316`,val:0},almost:{label:s.t(`ui.almostWatched5080`),color:`#eab308`,val:0},finished:{label:s.t(`ui.finished80`),color:`#22c55e`,val:0}};v.forEach(e=>{y[e.name]&&(y[e.name].val=Number(e.value||0))});let b=Object.values(y).reduce((e,t)=>e+t.val,0);window.openAttendanceDrilldown=async(e,t,n,f)=>{if(f!==0)try{let u=(await c.getJSON(r(`day=${e}&hour=${t}`))).sessions||[];d.showAction({title:`${n} — ${t}h00 (${f} ${s.t(`charts.sessions`)})`,bodyHtml:u.length>0?`
                <div class="ranking-list" style="max-height:360px; overflow-y:auto;">
                  ${u.map(e=>`
                    <div class="ranking-item" style="padding:0.6rem 0.75rem; border-radius:var(--radius-sm); background:var(--surface-nested); margin-bottom:0.4rem;">
                      <div style="width:28px; height:28px; border-radius:999px; background:rgba(99, 102, 241, 0.15); color:#6366f1; display:flex; align-items:center; justify-content:center; font-weight:700; font-size:0.75rem; flex-shrink:0;">
                        ${(e.username||`?`).charAt(0).toUpperCase()}
                      </div>
                      <div class="ranking-name" style="flex:1; min-width:0;">
                        <div style="display:flex; align-items:center; gap:0.4rem;">
                          <span style="font-weight:700;">${o.escapeHtml(e.username||`Utilisateur`)}</span>
                          <span class="badge ${e.playMethod===`DirectPlay`?`badge-success`:`badge-warning`}" style="font-size:0.65rem;">${o.escapeHtml(e.playMethod||`Stream`)}</span>
                        </div>
                        <div style="font-size:0.8rem; color:var(--foreground); margin-top:0.15rem; overflow:hidden; text-overflow:ellipsis; white-space:nowrap;">
                          ${o.escapeHtml(e.mediaTitle||s.t(`ui.media`))}
                        </div>
                        <div style="font-size:0.7rem; color:var(--muted-foreground); margin-top:0.1rem;">
                          ${e.durationMin||0} min • ${o.escapeHtml(e.clientName||`Client`)} • ${e.startedAt?new Date(e.startedAt).toLocaleTimeString(a.locale,{hour:`2-digit`,minute:`2-digit`}):``}
                        </div>
                      </div>
                    </div>
                  `).join(``)}
                </div>
              `:`<p class="text-muted-foreground text-sm">${s.t(`ui.noSessionInThisTimeSlot`)}</p>`,confirmText:s.t(`ui.viewLogs`),cancelText:s.t(`ui.close`),onConfirm:()=>l.navigate(i(`hour=${t}`))})}catch{u.error(s.t(`ui.theDetailsCouldNotBeLoaded`))}},_.innerHTML=`
          <!-- Row 1: Daily Plays & Plays by Library -->
          <div class="dash-grid-2">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`granular.playsPerDay`)}</div>
                  <div class="card-subtitle">${s.t(`ui.totalPlaysStartedEachDay`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-plays-per-day"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`dashboard.libraryPlays`)}</div>
                  <div class="card-subtitle">${s.t(`ui.dailyBreakdownByMediaCategory`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-plays-by-lib"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 2: Daily Duration & Duration by Library -->
          <div class="dash-grid-2">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.viewingTimePerDay`)}</div>
                  <div class="card-subtitle">${s.t(`ui.totalTimeWatchedEachDayHours`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-duration-per-day"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`granular.durationByLibTitle`)}</div>
                  <div class="card-subtitle">${s.t(`ui.timePerLibraryDayByDay`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-duration-by-lib"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 3: Hourly Averages -->
          <div class="dash-grid-2">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.playsByHour`)}</div>
                  <div class="card-subtitle">${s.t(`ui.playsStartedInEachHour`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-plays-hourly-avg"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.timeByHour`)}</div>
                  <div class="card-subtitle">${s.t(`ui.totalTimeWatchedInEachHour`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:280px;">
                <canvas id="chart-duration-hourly-avg"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 4: Attendance Heatmap 7x24 -->
          <div class="card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${s.t(`ui.hourlyAttendanceGrid7d24h`)}</div>
                <div class="card-subtitle">${s.t(`ui.attendanceByDayAndHourClick`)}</div>
              </div>
            </div>
            <div class="attendance-heatmap-container" style="padding:1rem;">
              <table class="attendance-table">
                <thead>
                  <tr>
                    <th class="attendance-row-lbl" style="width:70px;"></th>
                    ${Array.from({length:24},(e,t)=>`<th class="attendance-th">${t}h</th>`).join(``)}
                  </tr>
                </thead>
                <tbody>
                  ${p.map(e=>`
                    <tr>
                      <td class="attendance-row-lbl">${e.name}</td>
                      ${Array.from({length:24},(t,r)=>{let i=n.get(`${e.dow}-${r}`)||0;return`<td class="attendance-cell" style="background:${m(i)};" title="${s.t(`ui.dayAtHour00CountSession`,{day:e.name,hour:r,count:i})}" tabindex="0" role="button" data-attendance-day="${e.dow}" data-attendance-hour="${r}" data-attendance-name="${o.escapeHtml(e.name)}" data-attendance-count="${i}"></td>`}).join(``)}
                    </tr>
                  `).join(``)}
                </tbody>
              </table>
              <div class="heatmap-legend" style="padding-top:0.5rem;">
                <span>${s.t(`charts.less`)}</span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:rgba(148, 163, 184, 0.1);"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#0e4429;"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#006d32;"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#26a641;"></span>
                <span style="display:inline-block; width:12px; height:12px; border-radius:2px; background:#39d353;"></span>
                <span>${s.t(`charts.more`)}</span>
              </div>
            </div>
          </div>

          <!-- Row 5: Completion & Abandon Segments -->
          <div class="dash-grid-2">
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">Segments d'abandon</div>
                  <div class="card-subtitle">${s.t(`ui.sessionsByCompletionRange`)}</div>
                </div>
              </div>
              <div style="padding:1.25rem; display:flex; flex-direction:column; gap:0.9rem;">
                ${Object.values(y).map(e=>{let t=b>0?Math.round(e.val/b*100):0;return`
                    <div>
                      <div style="display:flex; justify-content:space-between; font-size:0.8rem; margin-bottom:0.3rem;">
                        <span style="font-weight:600;">${e.label}</span>
                        <span style="color:var(--muted-foreground); font-family:monospace;">${e.val} (${t}%)</span>
                      </div>
                      <div style="height:8px; background:var(--surface-nested, rgba(148,163,184,0.2)); border-radius:999px; overflow:hidden;">
                        <div style="height:100%; border-radius:999px; width:${t}%; background:${e.color}; transition:width 0.4s ease;"></div>
                      </div>
                    </div>
                  `}).join(``)}
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.completionRateByLibrary`)}</div>
                  <div class="card-subtitle">${s.t(`ui.averageShareWatchedBeforeStopping`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-avg-completion-lib"></canvas>
              </div>
            </div>
          </div>

          <!-- Row 6: Worst Completion & Audio & Subtitles -->
          <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 300px), 1fr)); gap:1.25rem;">
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.mostAbandonedTitles`)}</div>
                  <div class="card-subtitle">${s.t(`ui.contentStoppedEarlyByViewers`)}</div>
                </div>
              </div>
              <div class="ranking-list" style="padding:0.5rem 1rem 1rem;">
                ${(h.topAbandoned||[]).map((e,t)=>`
                  <a href="${e.mediaId?`/media/${e.mediaId}`:`#`}" class="ranking-item">
                    <span class="ranking-badge" style="background:rgba(239, 68, 68, 0.15); color:#ef4444;">#${t+1}</span>
                    <div class="ranking-name">
                      <span style="font-weight:700;" title="${o.escapeHtml(e.fullTitle||e.title)}">${o.escapeHtml(e.title)}</span>
                      <div style="font-size:0.72rem; color:var(--muted-foreground);">${s.t(`ui.countAbandonedPercentWatched`,{count:e.count||0,percent:e.completion||0})}</div>
                    </div>
                    <span class="badge badge-danger" style="font-size:0.72rem;">${e.completion||0}%</span>
                  </a>
                `).join(``)||`<div class="text-muted-foreground text-sm" style="padding:1rem;">${s.t(`ui.noEarlyStopRecorded`)}</div>`}
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.mostUsedAudioTracks`)}</div>
                  <div class="card-subtitle">${s.t(`ui.codecsAndLanguagesOfAudioStreams`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-audio-breakdown"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.subtitlesUsed`)}</div>
                  <div class="card-subtitle">${s.t(`ui.subtitleLanguagesAndFormats`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-subtitles-breakdown"></canvas>
              </div>
            </div>
          </div>
        `;let x=e=>_.querySelector(`#${e}`)?.closest(`.chart-card, .card`),S=Array.from(_.querySelectorAll(`.chart-card, .card`)),C=_.querySelector(`.attendance-heatmap-container`)?.closest(`.card`);C?.classList.add(`attendance-card`);let w=S.find(e=>e.textContent.includes(`Segments d'abandon`)),T=_.querySelector(`.ranking-list`)?.closest(`.card`);w.querySelector(`div[style*="padding:1.25rem"]`).innerHTML=`<div class="chart-wrap" style="height:300px"><canvas id="chart-abandon-segments"></canvas></div>`;for(let[e,t]of Array.from(T.querySelectorAll(`a`)).entries()){let n=(h.topAbandoned||[])[e];if(!n)continue;t.href=n.mediaId?`/media/${encodeURIComponent(n.mediaId)}`:`/media?q=${encodeURIComponent(n.fullTitle||n.title)}`,t.setAttribute(`data-link`,``);let r=document.createElement(`div`);r.className=`historical-completion-track`,r.innerHTML=`<span style="width:${Math.max(0,Math.min(100,n.completion||0))}%"></span>`,t.appendChild(r)}let E=[[x(`chart-plays-per-day`),x(`chart-duration-per-day`)],[x(`chart-plays-by-lib`),x(`chart-duration-by-lib`)],[x(`chart-plays-hourly-avg`),x(`chart-duration-hourly-avg`)],[C,x(`chart-avg-completion-lib`)],[w,T],[x(`chart-audio-breakdown`),x(`chart-subtitles-breakdown`)]],D=document.createDocumentFragment();E.forEach(e=>{let t=document.createElement(`div`);t.className=`dash-grid-2`,e.filter(Boolean).forEach(e=>t.appendChild(e)),D.appendChild(t)}),_.replaceChildren(D);let O=Object.entries(y).map(([e,t])=>({...t,name:e}));b>0?f.renderDoughnut(`chart-abandon-segments`,O.map(e=>s.t(`granular.${e.name}`)||e.label),O.map(e=>e.val),{colors:O.map(e=>e.color),onClick:e=>l.navigate(i(`completion=${encodeURIComponent(O[e].name)}`))}):f.showEmpty(`chart-abandon-segments`,s.t(`common.noData`));let k={"chart-plays-per-day":[`playsPerDay`,`playsPerDayDesc`],"chart-duration-per-day":[`durationPerDay`,`durationPerDayDesc`],"chart-plays-by-lib":[`playsByLibTitle`,`playsByLibDesc`],"chart-duration-by-lib":[`durationByLibTitle`,`durationByLibDesc`],"chart-plays-hourly-avg":[`playsHourlyAvg`,`playsHourlyAvgDesc`],"chart-duration-hourly-avg":[`durationHourlyAvg`,`durationHourlyAvgDesc`],"chart-avg-completion-lib":[`avgCompletionByLib`,`avgCompletionByLibDesc`],"chart-audio-breakdown":[`audioBreakdown`,`audioBreakdownDesc`],"chart-subtitles-breakdown":[`subtitles`,`subtitlesDesc`],"chart-abandon-segments":[`abandonSegments`,`abandonSegmentsDesc`]},A=(e,t,n)=>{e&&n.forEach((n,r)=>{let i=e.querySelector(r?`.card-subtitle`:`.card-title`);i&&(i.textContent=s.t(`${t}.${n}`)||i.textContent)})};Object.entries(k).forEach(([e,t])=>A(x(e),`granular`,t)),A(C,`granular`,[`attendanceHeatmap`,`attendanceHeatmapDesc`]),A(T,`granular`,[`worstCompletion`,`worstCompletionDesc`]);let j=[`#38bdf8`,`#22c55e`,`#f59e0b`,`#a855f7`,`#ec4899`,`#6366f1`,`#14b8a6`,`#f43f5e`],M=e=>e===`Unknown`?s.t(`granular.unassignedLibrary`)||`Bibliothèque non renseignée`:e,N=h.dailyData||[];if(N.length>0){let e=N.map(e=>e.time),t=N.map(e=>Number(e.totalPlays||0));f.renderBar(`chart-plays-per-day`,e,t,{label:s.t(`granular.playsPerDay`),backgroundColors:`#38bdf8`,onClick:e=>l.navigate(i(`dateFrom=${encodeURIComponent(N[e].time)}&dateTo=${encodeURIComponent(N[e].time)}`))})}else f.showEmpty(`chart-plays-per-day`,s.t(`ui.noDailyPlays`));if(N.length>0&&h.collections&&h.collections.length>0){let e=N.map(e=>e.time),t=h.collections.map((e,t)=>({label:M(e),data:N.map(t=>Number(t[`${e}_plays`]||0)),color:j[t%j.length]}));f.renderStackedBar(`chart-plays-by-lib`,e,t,{onClick:(e,t,n)=>l.navigate(i(`library=${encodeURIComponent(h.collections[n])}&dateFrom=${encodeURIComponent(N[e].time)}&dateTo=${encodeURIComponent(N[e].time)}`))})}else f.showEmpty(`chart-plays-by-lib`,s.t(`ui.noDataByLibrary`));if(N.length>0){let e=N.map(e=>e.time),t=N.map(e=>Number(e.totalDuration||0));f.renderArea(`chart-duration-per-day`,e,t,{label:s.t(`granular.durationPerDay`),color:`#a855f7`,isHours:!0,onClick:e=>l.navigate(i(`dateFrom=${encodeURIComponent(N[e].time)}&dateTo=${encodeURIComponent(N[e].time)}`))})}else f.showEmpty(`chart-duration-per-day`,s.t(`ui.noRecordedDuration`));if(N.length>0&&h.collections&&h.collections.length>0){let e=N.map(e=>e.time),t=h.collections.map((e,t)=>({label:M(e),data:N.map(t=>Number(t[`${e}_duration`]||0)),color:j[t%j.length]}));f.renderStackedBar(`chart-duration-by-lib`,e,t,{isHours:!0,onClick:(e,t,n)=>l.navigate(i(`library=${encodeURIComponent(h.collections[n])}&dateFrom=${encodeURIComponent(N[e].time)}&dateTo=${encodeURIComponent(N[e].time)}`))})}else f.showEmpty(`chart-duration-by-lib`,s.t(`ui.noDataByLibrary`));let P=h.hourlyData||[];if(P.length>0){let e=P.map(e=>e.time),t=P.map(e=>Number(e.plays||0));f.renderBar(`chart-plays-hourly-avg`,e,t,{label:`Lectures`,backgroundColors:`#eab308`})}else f.showEmpty(`chart-plays-hourly-avg`,s.t(`ui.noHourlyData`));if(P.length>0){let e=P.map(e=>e.time),t=P.map(e=>Number(e.duration||0));f.renderArea(`chart-duration-hourly-avg`,e,t,{label:s.t(`ui.totalTimeH`),color:`#22c55e`,isHours:!0})}else f.showEmpty(`chart-duration-hourly-avg`,s.t(`ui.noHourlyData`));let F=h.dropOffData||[];if(F.length>0){let e=F.map(e=>M(e.time)||`Bibliothèque`),t=F.map(e=>Number(e.completion||0));f.renderHorizontalBar(`chart-avg-completion-lib`,e,t,{backgroundColors:`#8b5cf6`,label:s.t(`granular.completionPct`),onClick:e=>l.navigate(i(`library=${encodeURIComponent(F[e].time)}`))})}else f.showEmpty(`chart-avg-completion-lib`,s.t(`ui.noCompletionData`));let I=h.audioData||g.audioChartData||[];if(I.length>0&&I.some(e=>(e.value||0)>0)){let e=I.map(e=>e.name||s.t(`common.unknown`)),t=I.map(e=>Number(e.value||0));f.renderDoughnut(`chart-audio-breakdown`,e,t,{isHours:!1,onClick:e=>l.navigate(i(`audio=${encodeURIComponent(I[e].name)}`))})}else f.showEmpty(`chart-audio-breakdown`,s.t(`ui.noRecordedAudioTrack`));let L=h.subtitleData||g.subtitleChartData||[];if(L.length>0&&L.some(e=>(e.value||0)>0)){let e=L.map(e=>e.name||`Désactivé`),t=L.map(e=>Number(e.value||0));f.renderDoughnut(`chart-subtitles-breakdown`,e,t,{isHours:!1,onClick:e=>l.navigate(i(`subtitle=${encodeURIComponent(L[e].name)}`))})}else f.showEmpty(`chart-subtitles-breakdown`,s.t(`ui.noSubtitlesUsed`))}let v=document.getElementById(`dash-deep-insights-container`);if(v){let e=g.categorized||{},t=e.movie||[],n=e.series||[],r=e.album||[],a=e.book||[],c=(e,t,n)=>`
          <div class="card">
            <div class="card-header" style="padding-bottom:0.5rem;">
              <div class="card-title" style="font-size:0.95rem;">${e}</div>
            </div>
            <div style="padding:0.5rem 0.75rem 0.75rem; display:flex; flex-direction:column; gap:0.4rem;">
              ${t.length===0?`<div class="text-muted-foreground text-xs" style="padding:0.5rem;">${n}</div>`:``}
              ${t.map((e,t)=>`
                <a class="category-media-item" href="/media?q=${encodeURIComponent(e.title)}" data-link>
                  <div style="display:flex; align-items:center; gap:0.4rem; overflow:hidden;">
                    <span style="font-size:0.75rem; color:var(--muted-foreground); width:16px;">${t+1}.</span>
                    <span style="font-size:0.82rem; font-weight:600; white-space:nowrap; overflow:hidden; text-overflow:ellipsis;" title="${o.escapeHtml(e.title)}">${o.escapeHtml(e.title)}</span>
                  </div>
                  <span class="badge badge-secondary" style="font-size:0.7rem; font-family:monospace; shrink-0;">${e.plays} ${s.t(`deepInsights.views`)} · ${e.duration}h</span>
                </a>
              `).join(``)}
            </div>
          </div>
        `;v.innerHTML=`
          <!-- Categorized Top Media Cards (4 cards) -->
          <div style="display:grid; grid-template-columns:repeat(2, minmax(0, 1fr)); gap:1rem; margin-bottom:1.25rem;">
            ${c(s.t(`deepInsights.topMovies`),t,s.t(`deepInsights.noMovies`))}
            ${c(s.t(`deepInsights.topSeries`),n,s.t(`deepInsights.noSeries`))}
            ${c(s.t(`deepInsights.topAlbums`),r,s.t(`deepInsights.noAlbums`))}
            ${c(s.t(`deepInsights.topBooks`),a,s.t(`deepInsights.noBooks`))}
          </div>

          <!-- Top Genres -->
          ${(g.topGenres||[]).length>0?`
            <div class="card" style="margin-bottom:1.25rem;">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`deepInsights.topGenres`)||`Top Genres`}</div>
                  <div class="card-subtitle">${s.t(`deepInsights.genresDesc`)||`Styles et catégories les plus visionnés`}</div>
                </div>
              </div>
              <div style="padding:1rem;">
                <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 280px), 1fr)); gap:1rem;">
                  ${g.topGenres.map((e,t)=>{let n=g.topGenres[0]?.plays||1,r=Math.round(e.plays/n*100),i=[`#38bdf8`,`#22c55e`,`#a855f7`,`#f59e0b`,`#ec4899`,`#06b6d4`,`#eab308`,`#ef4444`,`#6366f1`,`#14b8a6`],a=i[t%i.length];return`
                      <a href="/media/all?genre=${encodeURIComponent(e.name)}" data-link style="display:flex; align-items:center; gap:0.6rem; font-size:0.8rem;">
                        <span style="width:20px; text-align:right; color:var(--muted-foreground);">${t+1}.</span>
                        <div style="flex:1; min-width:0;">
                          <div style="display:flex; justify-content:space-between; margin-bottom:0.25rem;">
                            <span style="font-weight:600; overflow:hidden; text-overflow:ellipsis; white-space:nowrap;">${o.escapeHtml(e.name)}</span>
                            <span style="font-size:0.75rem; color:var(--muted-foreground); margin-left:0.5rem; font-family:monospace;">${e.plays} v. · ${e.duration}h</span>
                          </div>
                          <div style="height:6px; background:var(--surface-nested, rgba(148,163,184,0.2)); border-radius:999px; overflow:hidden;">
                            <div style="height:100%; border-radius:999px; width:${r}%; background:${a}; transition:width 0.4s ease;"></div>
                          </div>
                        </div>
                      </a>
                    `}).join(``)}
                </div>
              </div>
            </div>
          `:``}

          <!-- Top Clients & Stream Methods -->
          <div class="dash-grid-2" style="margin-bottom:1.25rem;">
            <div class="card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`deepInsights.topClients`)||`Top Clients`}</div>
                  <div class="card-subtitle">${s.t(`deepInsights.topClientsDesc`)||`Applications de lecture les plus sollicitées`}</div>
                </div>
              </div>
              <div class="ranking-list" style="padding:0.75rem 1rem 1rem;">
                ${(g.topClients||[]).map((e,t)=>`
                  <a href="${i(`client=${encodeURIComponent(e.clientName||``)}`)}" data-link class="ranking-item">
                    <span class="ranking-badge">#${t+1}</span>
                    <span class="ranking-name">${o.escapeHtml(e.clientName||`?`)}</span>
                    <span class="ranking-value font-mono">${e.count} ${s.t(`charts.sessions`)}</span>
                  </a>
                `).join(``)||`<div class="text-muted-foreground text-sm" style="padding:1rem;">${s.t(`ui.noRecordedClient`)}</div>`}
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.playbackMethods`)}</div>
                  <div class="card-subtitle">DirectPlay vs DirectStream vs Transcode</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-stream-methods"></canvas>
              </div>
            </div>
          </div>

          <!-- Pro Telemetry: Resolution & Devices -->
          <div class="dash-grid-2" style="margin-bottom:1.25rem;">
            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.resolutions`)}</div>
                  <div class="card-subtitle">${s.t(`ui.videoQualityPlayed4k1080p720p`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-resolution-matrix"></canvas>
              </div>
            </div>

            <div class="chart-card">
              <div class="card-header">
                <div class="card-title-group">
                  <div class="card-title">${s.t(`ui.devices`)}</div>
                  <div class="card-subtitle">${s.t(`ui.modelsOfThePlaybackDevices`)}</div>
                </div>
              </div>
              <div class="chart-wrap" style="height:260px;">
                <canvas id="chart-device-ecosystem"></canvas>
              </div>
            </div>
          </div>

          <!-- Key Figures (Acteurs, Réalisateurs, Studios) -->
          <div class="card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${s.t(`ui.leadingActorsDirectorsAndStudios`)}</div>
                <div class="card-subtitle">${s.t(`ui.mostWatchedPeopleOnYourServer`)}</div>
              </div>
            </div>
            <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 280px), 1fr)); gap:1rem; padding:1rem;">
              <div class="app-surface-soft p-4 rounded-lg">
                <h4 style="font-weight:700; font-size:0.85rem; margin-bottom:0.75rem;">${s.t(`deepInsights.topActors`)||`Top Acteurs`}</h4>
                <div class="ranking-list">
                  ${(g.topActors||[]).slice(0,5).map((e,t)=>`
                    <div class="ranking-item">
                      <span class="ranking-badge">#${t+1}</span>
                      <span class="ranking-name">${o.escapeHtml(e.name)}</span>
                      <span class="ranking-value">${s.t(`ui.countMovies`,{count:e.count})}</span>
                    </div>
                  `).join(``)||`<div class="text-muted-foreground text-sm">${s.t(`common.noData`)}</div>`}
                </div>
              </div>
              <div class="app-surface-soft p-4 rounded-lg">
                <h4 style="font-weight:700; font-size:0.85rem; margin-bottom:0.75rem;">${s.t(`deepInsights.topDirectors`)||`Top Réalisateurs`}</h4>
                <div class="ranking-list">
                  ${(g.topDirectors||[]).slice(0,5).map((e,t)=>`
                    <div class="ranking-item">
                      <span class="ranking-badge">#${t+1}</span>
                      <span class="ranking-name">${o.escapeHtml(e.name)}</span>
                      <span class="ranking-value">${s.t(`ui.countMovies`,{count:e.count})}</span>
                    </div>
                  `).join(``)||`<div class="text-muted-foreground text-sm">${s.t(`common.noData`)}</div>`}
                </div>
              </div>
              <div class="app-surface-soft p-4 rounded-lg">
                <h4 style="font-weight:700; font-size:0.85rem; margin-bottom:0.75rem;">${s.t(`deepInsights.topStudios`)||`Top Studios`}</h4>
                <div class="ranking-list">
                  ${(g.topStudios||[]).slice(0,5).map((e,t)=>`
                    <div class="ranking-item">
                      <span class="ranking-badge">#${t+1}</span>
                      <span class="ranking-name">${o.escapeHtml(e.name)}</span>
                      <span class="ranking-value">${s.t(`ui.countTitles`,{count:e.count})}</span>
                    </div>
                  `).join(``)||`<div class="text-muted-foreground text-sm">${s.t(`common.noData`)}</div>`}
                </div>
              </div>
            </div>
          </div>
        `;let u=Array.from(v.children).at(-1),d=document.createElement(`div`);d.className=`dash-grid-2`,d.style.marginBottom=`1.25rem`,d.innerHTML=[`audio`,`subtitle`].map(e=>`<div class="chart-card"><div class="card-header"><div class="card-title-group"><div class="card-title">${s.t(e===`audio`?`granular.audioBreakdown`:`granular.subtitles`)}</div><div class="card-subtitle">${s.t(e===`audio`?`granular.audioBreakdownDesc`:`granular.subtitlesDesc`)}</div></div></div><div class="chart-wrap" style="height:300px"><canvas id="chart-deep-${e}"></canvas></div></div>`).join(``),v.insertBefore(d,u),[`audio`,`subtitle`].forEach(e=>{let t=g[e===`audio`?`audioChartData`:`subtitleChartData`]||[];t.some(e=>e.value>0)?f.renderDoughnut(`chart-deep-${e}`,t.map(e=>e.name===`None`?s.t(`common.none`):e.name),t.map(e=>e.value),{onClick:n=>l.navigate(i(`hideZapped=true&${e}=${encodeURIComponent(t[n].name)}`))}):f.showEmpty(`chart-deep-${e}`,s.t(e===`audio`?`deepInsights.noAudioData`:`deepInsights.noSubtitleData`))}),Object.entries({"chart-stream-methods":[`streamMethods`,`streamMethodsDesc`],"chart-resolution-matrix":[`resolutionMatrix`,`resolutionMatrixDesc`],"chart-device-ecosystem":[`deviceEcosystem`,`deviceEcosystemDesc`]}).forEach(([e,t])=>{let n=v.querySelector(`#${e}`)?.closest(`.chart-card`);t.forEach((e,t)=>{let r=n?.querySelector(t?`.card-subtitle`:`.card-title`);r&&(r.textContent=s.t(`deepInsights.${e}`)||r.textContent)})});let p=g.streamMethodsChartData||[];if(p.length>0&&p.some(e=>(e.value||0)>0)){let e=p.map(e=>e.name||`?`),t=p.map(e=>Number(e.value||0));f.renderDoughnut(`chart-stream-methods`,e,t,{colors:[`#10b981`,`#f59e0b`,`#3b82f6`,`#a855f7`],isHours:!1})}else f.showEmpty(`chart-stream-methods`,s.t(`ui.noStreamingMethod`));let m=g.resolutionChartData||[];if(m.length>0&&m.some(e=>(e.value||0)>0)){let e=m.map(e=>e.name===`Unknown`?s.t(`deepInsights.missingResolution`)||`Résolution non renseignée`:e.name||`?`),t=m.map(e=>Number(e.value||0));f.renderDoughnut(`chart-resolution-matrix`,e,t,{isHours:!1,onClick:e=>l.navigate(i(`hideZapped=true&resolution=${encodeURIComponent(m[e].name)}`))})}else f.showEmpty(`chart-resolution-matrix`,s.t(`ui.noRecordedResolution`));let h=g.applicationChartData||(g.topClients||[]).map(e=>({name:e.clientName,value:e.count,client:e.clientName}));if(h.length>0&&h.some(e=>(e.value||0)>0)){let e=h.map(e=>e.name||`?`),t=h.map(e=>Number(e.value||0));f.renderDoughnut(`chart-device-ecosystem`,e,t,{isHours:!1,onClick:e=>l.navigate(i(`hideZapped=true&client=${encodeURIComponent(h[e].client)}${h[e].device?`&device=`+encodeURIComponent(h[e].device):``}`))})}else f.showEmpty(`chart-device-ecosystem`,s.t(`ui.noRecordedDevice`))}}catch(n){!t.aborted&&e===p&&(document.getElementById(`dash-granular-container`).innerHTML=`<div class="empty-state">${o.escapeHtml(n.message)}</div>`,u.error(n.message))}}}function u(e,{pageSignal:t,filterParams:n}){let{Utils:r,I18n:i,API:a,Toast:o,ChartHelper:s}=e,c=0;return async()=>{let e=++c;try{let o=n(),[l,u]=await Promise.all([a.getJSON(`/api/stats/network?${o.toString()}`),a.getJSON(`/api/geo-stats`).catch(e=>({locations:[],error:e.message}))]);if(t.aborted||e!==c)return;let d=document.getElementById(`dash-network-container`);if(!d)return;let f=l.stats||{totalSessions:0,directPlaySessions:0,transcodeSessions:0,directStreamSessions:0,transcodePercent:0,totalTranscodeDuration:0},p=l.coupableTable||[];d.innerHTML=`
        <!-- 4 Network KPI Cards -->
        <div class="stat-grid-4">
          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">${i.t(`network.totalSessions`)||`Sessions totales`}</span>
              <svg class="nav-icon text-blue" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><polygon points="10 8 16 12 10 16 10 8" fill="currentColor"/></svg>
            </div>
            <div class="stat-num metric-glow-cyan">${f.totalSessions}</div>
            <div class="stat-desc text-emerald" style="font-weight:600;">${f.directPlaySessions} DirectPlay</div>
          </div>

          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">${i.t(`network.transcodeRate`)||`Taux de transcodage`}</span>
              <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M21.5 2v6h-6M21.34 15.57a10 10 0 1 1-.57-8.38l5.67-5.67"/></svg>
            </div>
            <div class="stat-num metric-glow-amber">${f.transcodePercent}%</div>
            <div class="stat-desc">${i.t(`ui.countTranscodedPlays`,{count:f.transcodeSessions})}</div>
          </div>

          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">DirectStream (Remux)</span>
              <svg class="nav-icon text-blue" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="15" x="2" y="3" rx="2"/></svg>
            </div>
            <div class="stat-num metric-glow-blue">${f.directStreamSessions}</div>
            <div class="stat-desc">${i.t(`network.remuxed`)||`Conteneur modifié sans ré-encodage vidéo`}</div>
          </div>

          <div class="stat-card-modern">
            <div class="stat-header">
              <span class="stat-title">${i.t(`network.transcodeDuration`)||`Durée de transcodage`}</span>
              <svg class="nav-icon text-rose" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/></svg>
            </div>
            <div class="stat-num metric-glow-rose">${Math.round((f.totalTranscodeDuration||0)/3600)}h</div>
            <div class="stat-desc">${i.t(`network.transcodeDurationDesc`)||`Temps machine cumulé`}</div>
          </div>
        </div>

        <!-- 2 Network Charts -->
        <div class="dash-grid-2">
          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${i.t(`network.directVsTranscodeByHour`)||`DirectPlay vs Transcode par heure`}</div>
                <div class="card-subtitle">${i.t(`network.directVsTranscodeByHourDesc`)||`Répartition temporelle des méthodes de flux`}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:280px;">
              <canvas id="chart-net-transcode-hourly"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${i.t(`network.transcodeByClient`)||`Transcodage par client`}</div>
                <div class="card-subtitle">${i.t(`network.transcodeByClientDesc`)||`Pourcentage de sessions transcodées par application`}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:280px;">
              <canvas id="chart-net-client-transcode"></canvas>
            </div>
          </div>
        </div>

        <!-- Tableau des Coupables -->
        <div class="card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">${i.t(`network.mostTranscoded`)||`🚨 Tableau des Coupables (Titres les plus transcodés)`}</div>
              <div class="card-subtitle">${i.t(`network.mostTranscodedDesc`)||`Fichiers consommant le plus de ressources CPU/GPU avec motif identifié`}</div>
            </div>
          </div>
          <div style="padding:1rem; overflow-x:auto;">
            ${p.length>0?`
              <table class="table-modern">
                <thead>
                  <tr>
                    <th>${i.t(`network.colMedia`)||`Média`}</th>
                    <th>${i.t(`network.colResolution`)||`Résolution`}</th>
                    <th style="text-align:center;">${i.t(`network.colSessions`)||`Sessions`}</th>
                    <th style="text-align:center;">${i.t(`network.colDuration`)||`Durée`}</th>
                    <th>${i.t(`network.colCause`)||`Cause principale`}</th>
                    <th>${i.t(`network.colClient`)||`Client principal`}</th>
                  </tr>
                </thead>
                <tbody>
                  ${p.map((e,t)=>`
                    <tr>
                      <td>
                        <div style="display:flex; align-items:center; gap:0.5rem;">
                          <span style="font-size:0.75rem; color:var(--muted-foreground);">${t+1}.</span>
                          <span style="font-weight:600;" title="${r.escapeHtml(e.fullTitle||e.title)}">${r.escapeHtml(e.title)}</span>
                        </div>
                      </td>
                      <td>
                        <span class="badge ${e.resolution===`4K`?`badge-warning`:`badge-info`}" style="font-size:0.7rem;">${r.escapeHtml(e.resolution&&e.resolution!==`Unknown`?e.resolution:i.t(`common.unknown`))}</span>
                      </td>
                      <td style="text-align:center; font-weight:700;" class="metric-glow-amber">${e.count}</td>
                      <td style="text-align:center; font-size:0.8rem;">${e.durationMin} min</td>
                      <td>
                        <span class="badge badge-danger" style="font-size:0.72rem;">${r.escapeHtml(e.mainReason||`Transcode`)}</span>
                      </td>
                      <td>
                        <span style="font-size:0.8rem; color:var(--muted-foreground);">${r.escapeHtml(e.topClient||i.t(`common.unknown`))}</span>
                      </td>
                    </tr>
                  `).join(``)}
                </tbody>
              </table>
            `:`<div class="text-muted-foreground text-sm" style="padding:1.5rem; text-align:center;">${i.t(`ui.noTranscodedSessionInThisPeriod`)}</div>`}
          </div>
        </div>

        <!-- Geographic Distribution -->
        <div class="card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">🌍 ${i.t(`ui.whereConnectionsComeFrom`)}</div>
              <div class="card-subtitle">${i.t(`ui.locationOfRecordedClientIpAddresses`)}</div>
            </div>
          </div>
          <div style="padding:1rem;">
            <div class="ranking-list">
              ${u.error?`<p role="status">${r.escapeHtml(u.error)}</p>`:``}
              ${u.message?`<p role="status">${r.escapeHtml(u.message)}</p>`:``}
              ${(u.locations||[]).slice(0,10).map((e,t)=>`
                <div class="ranking-item">
                  <span class="ranking-badge">🌍</span>
                  <span class="ranking-name">${r.escapeHtml(e.kind===`local`?i.t(`ui.localNetwork`):e.kind===`missing`?i.t(`ui.locationNotRecorded`):[e.city,e.country].filter(Boolean).join(`, `))}</span>
                  <span class="ranking-value">${e.sessions||0} ${i.t(`charts.sessions`)}</span>
                </div>
              `).join(``)||`<div class="text-muted-foreground text-sm">${i.t(`ui.noGeographicDataRecorded`)}</div>`}
            </div>
          </div>
        </div>
      `;let m=l.hourlyData||[];if(m.length>0){let e=m.map(e=>e.hour||e.time||e.Hour||e.Time),t=[{label:`DirectPlay`,data:m.map(e=>e.DirectPlay==null?e.directPlay||0:e.DirectPlay),color:`#10b981`},{label:`Transcode`,data:m.map(e=>e.Transcode==null?e.transcode||0:e.Transcode),color:`#f59e0b`},{label:`DirectStream`,data:m.map(e=>e.DirectStream==null?e.directStream||0:e.DirectStream),color:`#3b82f6`}];s.renderStackedArea(`chart-net-transcode-hourly`,e,t)}else s.showEmpty(`chart-net-transcode-hourly`,i.t(`ui.noHourlyNetworkData`));if(l.clientTranscodeData&&l.clientTranscodeData.length>0){let e=l.clientTranscodeData.map(e=>e.name),t=l.clientTranscodeData.map(e=>e.transcodePercent||0);s.renderHorizontalBar(`chart-net-client-transcode`,e,t,{backgroundColors:`#f97316`,label:i.t(`ui.transcoded`)})}else s.showEmpty(`chart-net-client-transcode`,i.t(`ui.noClientTranscoding`))}catch(n){if(!t.aborted&&e===c){let e=document.getElementById(`dash-network-container`);e&&(e.innerHTML=`<div class="empty-state">${r.escapeHtml(n.message)}</div>`),o.error(n.message)}}}}async function d(e){let{State:t,Utils:n,I18n:r,API:i,Auth:a,Router:o,Toast:s,Modal:d,ChartHelper:f}=e;document.body.classList.remove(`is-auth-page`);let p=document.getElementById(`app-main`),m=t.pageController.signal,h,g,_,v,y;t.pageCleanups.push(()=>{clearInterval(h),clearInterval(g),clearInterval(_),v?.close(),delete window.openSendMessageModal,delete window.confirmKillStream,delete window.openAttendanceDrilldown,delete window._setMsgTimeout});let b=new URLSearchParams(window.location.search),x=b.get(`timeRange`)||`7d`;[`1d`,`24h`,`7d`,`30d`,`90d`,`365d`,`all`,`custom`].includes(x)||(x=`7d`),x===`24h`&&(x=`1d`);let S=b.get(`from`)||``,C=b.get(`to`)||``,w=e=>{e.set(`timeRange`,x),x===`custom`&&(e.set(`from`,S),e.set(`to`,C))},T=b.get(`type`)||``,E=b.get(`servers`)||``;if(!b.has(`servers`))try{E=localStorage.getItem(`jellytrack:server-scope`)||``}catch{}let D=(b.get(`excludeTypes`)||``).split(`,`).filter(Boolean),O=b.get(`excludeLibs`)||``,k=e=>{T&&e.set(`type`,T),D.length&&e.set(`excludeTypes`,D.join(`,`)),O&&e.set(`excludeLibs`,O)},A=e=>e===`Audio`?`MusicAlbum`:e,j=()=>document.querySelectorAll(`#dash-media-filter .header-filter-btn`).forEach(e=>{let t=e.dataset.type,n=T?t===T:t?D.length>0&&!D.includes(A(t)):D.length===0;e.classList.toggle(`active`,n),e.setAttribute(`aria-pressed`,String(n))}),M=()=>{let e=E.split(`,`).filter(Boolean);document.querySelectorAll(`#dash-server-filter-container .header-filter-btn`).forEach(t=>{let n=t.dataset.serverId?e.includes(t.dataset.serverId):e.length===0;t.classList.toggle(`active`,n),t.setAttribute(`aria-pressed`,String(n))})},N=(e=``)=>{let t=new URLSearchParams(e);return V!==`overview`&&!t.has(`hideZapped`)&&t.set(`hideZapped`,`false`),t.set(`days`,x===`all`||x===`custom`||t.has(`dateFrom`)?`all`:String(parseInt(x,10)||7)),T&&!t.has(`type`)&&t.set(`type`,T),D.length&&t.set(`excludeTypes`,D.join(`,`)),O&&t.set(`excludeLibs`,O),E&&t.set(`servers`,E),x===`custom`&&!t.has(`dateFrom`)&&(t.set(`dateFrom`,S),t.set(`dateTo`,C)),`/logs?`+t.toString()},P=(e,t=!1)=>{let n=new URLSearchParams(e);return t||w(n),k(n),E&&n.set(`servers`,E),t&&K!==`_total`&&n.set(`type`,K),`/api/heatmap-detail?`+n.toString()},F=()=>{let e=new URLSearchParams;return w(e),k(e),E&&e.set(`servers`,E),e},I={pageSignal:m,filterParams:F,heatmapURL:P,historyURL:N},L=c(e,I),R=l(e,I),z=u(e,I),B=!1,V=`overview`,H=[],U=0,W=!0,G=new Date().getFullYear(),K=`_total`,q=new Date().getFullYear(),J=[6,0,1,2,3,4,5,7,8,9],Y=[...J];try{let e=JSON.parse(localStorage.getItem(`JellyTrack-dashboard-order`)||`null`);Array.isArray(e)&&e.length===J.length&&new Set(e).size===J.length&&e.every(e=>J.includes(e))&&(Y=e)}catch{}let ee=window.JellyTrackUI.dashboardFrame(p,{t:r.t.bind(r),locale:t.locale});window.openSendMessageModal=(e,t,a,o)=>{let c=10,l=[r.t(`ui.theServerRestartsIn5Minutes`),r.t(`ui.pleaseSwitchToDirectPlayOr`),r.t(`ui.technicalMaintenanceInProgressOnThe`),r.t(`ui.enjoyTheMovie`)];d.showAction({title:r.t(`ui.sendAMessageToName`,{name:t}),bodyHtml:`
        <div style="font-size:0.85rem; color:var(--muted-foreground); margin-bottom:0.75rem;">
          ${r.t(`ui.thisMessagePopsUpAtOnce`,{title:n.escapeHtml(a)})}
        </div>
        <div style="margin-bottom:0.75rem;">
          <span style="font-size:0.75rem; font-weight:600; color:var(--muted-foreground); display:block; margin-bottom:0.35rem;">${r.t(`ui.readyMadeMessages`)}</span>
          <div class="canned-pills">
            ${l.map(e=>`<button type="button" class="canned-btn" data-canned-message="${n.escapeHtml(e)}">${e}</button>`).join(``)}
          </div>
        </div>
        <div style="margin-bottom:0.75rem;">
          <label style="font-size:0.75rem; font-weight:600; display:block; margin-bottom:0.25rem;">${r.t(`ui.popUpTitle`)}</label>
          <input type="text" id="send-msg-header" class="form-input w-full" value="${r.t(`ui.messageFromTheAdministrator`)}" />
        </div>
        <div style="margin-bottom:0.75rem;">
          <label style="font-size:0.75rem; font-weight:600; display:block; margin-bottom:0.25rem;">${r.t(`ui.messageText`)}</label>
          <textarea id="send-msg-text" class="form-input w-full" rows="3" placeholder="${r.t(`ui.writeYourMessage`)}" style="resize:none;"></textarea>
        </div>
        <div style="display:flex; align-items:center; justify-content:space-between; font-size:0.75rem; color:var(--muted-foreground);">
          <span>${r.t(`ui.displayTime`)}</span>
          <div style="display:flex; gap:0.3rem;">
            <button type="button" class="time-pill-btn" id="btn-sec-5" data-message-timeout="5">5s</button>
            <button type="button" class="time-pill-btn active" id="btn-sec-10" data-message-timeout="10">10s</button>
            <button type="button" class="time-pill-btn" id="btn-sec-30" data-message-timeout="30">30s</button>
          </div>
        </div>
      `,confirmText:r.t(`ui.sendToJellyfin`),cancelText:r.t(`ui.cancel`),onConfirm:async()=>{let t=document.getElementById(`send-msg-header`)?.value||r.t(`ui.messageFromTheAdministrator`),n=document.getElementById(`send-msg-text`)?.value?.trim();if(!n)s.error(r.t(`ui.pleaseEnterAMessage`));else try{await i.postJSON(`/api/jellyfin/send-message`,{sessionId:e,serverId:o,header:t,message:n,text:n,timeoutMs:c*1e3}),s.success(r.t(`ui.messageSentToJellyfin`))}catch(e){s.error(e.message)}}}),window._setMsgTimeout=e=>{c=e,[`5`,`10`,`30`].forEach(t=>{let n=document.getElementById(`btn-sec-${t}`);n&&n.classList.toggle(`active`,t===String(e))})}},window.confirmKillStream=(e,t,a)=>{d.showAction({title:r.t(`dashboard.killStream`)||`Arrêter le flux`,bodyHtml:`<p>${r.t(`ui.forceThisPlaybackToStop`)} <b>${n.escapeHtml(t||`Session`)}</b> ?</p>`,confirmText:r.t(`ui.stopPlayback`),cancelText:r.t(`ui.cancel`),onConfirm:async()=>{try{await i.postJSON(`/api/jellyfin/kill-stream`,{sessionId:e,serverId:a}),s.success(r.t(`ui.streamStopped`)),X()}catch(e){s.error(e.message||r.t(`ui.theStreamCouldNotBeStopped`))}}})};let te=async()=>{if(t.navigation.multiServer)try{let e=await i.getJSON(`/api/settings/jellyfin-servers`).catch(()=>null);if(m.aborted)return;let a=e&&e.servers?e.servers:[];if(t.navigation.multiServer&&a.length>1){let e=document.getElementById(`dash-server-filter-container`);e&&(e.style.display=`inline-flex`,e.innerHTML=`
            <button class="header-filter-btn active" data-server-id="">
              <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="22 3 2 3 10 12.46 10 19 14 21 14 12.46 22 3"/></svg>
              <span>${r.t(`common.all`)||`Tout`}</span>
            </button>
            ${a.map(e=>{let t=e.id||e.jellyfinServerId||``,r=e.name||e.url||t;return`
                <button class="header-filter-btn" data-server-id="${t}">
                  <svg class="nav-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="8" x="2" y="2" rx="2" ry="2"/><rect width="20" height="8" x="2" y="14" rx="2" ry="2"/><line x1="6" y1="6" x2="6.01" y2="6"/><line x1="6" y1="18" x2="6.01" y2="18"/></svg>
                  <span>${n.escapeHtml(r)}</span>
                </button>
              `}).join(``)}
          `,e.querySelectorAll(`.header-filter-btn`).forEach(e=>{e.addEventListener(`click`,()=>{let t=e.dataset.serverId,n=E.split(`,`).filter(Boolean);n=t?n.includes(t)?n.filter(e=>e!==t):[...n,t]:[],E=n.join(`,`);try{E?localStorage.setItem(`jellytrack:server-scope`,E):localStorage.removeItem(`jellytrack:server-scope`)}catch{}document.cookie=`jellytrack_server_scope=${encodeURIComponent(E)}; path=/; max-age=${E?31536e3:0}; samesite=lax`,M(),$(),X()})}),M())}}catch{}},ne=async e=>{try{let a=e||await i.getJSON(`/api/admin/health`);if(m.aborted)return;let o=document.getElementById(`dash-system-health-container`);o&&window.JellyTrackUI.dashboardHealth(o,{health:a,locale:t.locale,t:r.t.bind(r),icon:window.JellyTrackNavigation.icon,timeAgo:n.timeAgo})}catch{}},re=async e=>{try{let a=e||await i.getJSON(`/api/hardware`);if(m.aborted)return;let o=document.getElementById(`dash-hardware-container`);o&&a?.cpu&&window.JellyTrackUI.dashboardHardware(o,{hardware:a,locale:t.locale,t:r.t.bind(r),icon:window.JellyTrackNavigation.icon,timeAgo:n.timeAgo})}catch{}},ie=()=>{v?.close(),y=E,v=new EventSource(`/api/dashboard/live`+(y?`?servers=`+encodeURIComponent(y):``)),v.addEventListener(`dashboard`,e=>{if(!m.aborted)try{let t=JSON.parse(e.data);t.streams&&X(t.streams),t.hardware&&re(t.hardware),t.health&&ne(t.health)}catch(e){console.error(`Invalid dashboard event`,e)}}),v.addEventListener(`revoked`,()=>{v.close(),a.checkSession().then(()=>o.renderCurrent())})},X=async e=>{if(v&&y!==E&&ie(),!document.hidden)try{let n=e||await i.getJSON(`/api/streams${E?`?servers=${encodeURIComponent(E)}`:``}`);if(m.aborted)return;H=n.streams||[],U=n.totalBandwidthMbps||0,W=n.bandwidthKnown!==!1,t.activeStreamsCount=H.length;let r=document.getElementById(`dash-active-streams`);r&&(r.textContent=H.length);let a=document.getElementById(`topbar-live-streams-count`);a&&(a.textContent=H.length),ae()}catch{}},ae=()=>{let e=document.getElementById(`dash-live-streams-body`);if(!e)return;let n=document.getElementById(`dash-live-header-info`);if(n){let e=H.length&&W&&U>0?` (${U} Mbps)`:``;n.textContent=`${H.length} ${r.t(`dashboard.activeStreams`)||`flux actifs`}${e}`}window.JellyTrackUI.dashboardLive(e,{streams:H,liveBandwidth:U,liveBandwidthKnown:W,multiServer:!!t.navigation.multiServer,isAdmin:!!t.user?.isAdmin,t:r.t.bind(r)})},Z=null,oe=0,se=async()=>{try{let e=x===`all`?`all`:parseInt(x,10)||7,t=new URLSearchParams;t.set(`days`,String(e)),w(t),k(t),E&&t.set(`servers`,E);let r=++oe,a=await i.getJSON(`/api/dashboard?${t.toString()}`);if(r!==oe||(Z=a,m.aborted))return;ee.setToday(n.formatNumber(Z.todayPlays||0),n.formatNumber(Number(Z.todayHours)||0)+`h`,n.formatNumber(Z.todayActiveUsers||0)),ce(),L()}catch(e){m.aborted||s.error(e.message||`Erreur de chargement du tableau de bord`)}},ce=()=>{let e=document.getElementById(`dash-draggable-container`);if(!e||!Z)return;let i=document.getElementById(`dash-server-comparison`);t.navigation.multiServer&&(i||(i=document.createElement(`section`),i.id=`dash-server-comparison`,i.className=`card`,document.getElementById(`dash-server-filter-container`)?.parentElement.after(i)),i.innerHTML=`<h3>${r.t(`ui.activityByServer`)}</h3>${(Z.serverActivity||[]).map(e=>`<p>${n.escapeHtml(e.name)} : ${r.t(`ui.playsPlaySHoursH`,{plays:Number(e.plays),hours:Number(e.hours).toFixed(1)})}</p>`).join(``)}`);let a=Z,o=a.breakdown||{movieViews:0,movieHours:0,seriesViews:0,seriesHours:0,musicViews:0,musicHours:0,booksViews:0,booksHours:0},s={0:()=>``,1:()=>`
        <div class="stat-grid-4">
          <a href="${N(`type=Movie`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${r.t(`charts.movies`)}</span>
              <svg class="nav-icon text-blue" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 3v18M17 3v18M3 7.5h4M3 12h18M3 16.5h4M17 7.5h4M17 16.5h4"/></svg>
            </div>
            <div class="metric-glow-blue" style="font-size:1.6rem; font-weight:800;">${o.movieViews||0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${r.t(`common.views`)}</span></div>
            <div style="font-size:0.75rem; color:#3b82f6; font-weight:600;">${r.t(`ui.hourshWatched`,{hours:o.movieHours||0})}</div>
          </a>

          <a href="${N(`type=Episode`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${r.t(`charts.series`)}</span>
              <svg class="nav-icon text-emerald" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect width="20" height="15" x="2" y="7" rx="2"/><polyline points="17 2 12 7 7 2"/></svg>
            </div>
            <div class="metric-glow-emerald" style="font-size:1.6rem; font-weight:800;">${o.seriesViews||0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${r.t(`charts.plays`)}</span></div>
            <div style="font-size:0.75rem; color:#10b981; font-weight:600;">${r.t(`ui.hourshWatched`,{hours:o.seriesHours||0})}</div>
          </a>

          <a href="${N(`type=Audio`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${r.t(`charts.music`)}</span>
              <svg class="nav-icon text-amber" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>
            </div>
            <div class="metric-glow-amber" style="font-size:1.6rem; font-weight:800;">${o.musicViews||0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${r.t(`dashboard.musicTitles`)}</span></div>
            <div style="font-size:0.75rem; color:#f59e0b; font-weight:600;">${r.t(`ui.hourshListened`,{hours:o.musicHours||0})}</div>
          </a>

          <a href="${N(`type=AudioBook`)}" data-link class="breadcrumb-card">
            <div style="display:flex; justify-content:space-between; align-items:center;">
              <span style="font-size:0.82rem; font-weight:600; opacity:0.8;">${r.t(`charts.books`)}</span>
              <svg class="nav-icon text-violet" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H20v20H6.5a2.5 2.5 0 0 1-2.5-2.5Z"/><path d="M6 6h10M6 10h10"/></svg>
            </div>
            <div class="metric-glow-violet" style="font-size:1.6rem; font-weight:800;">${o.booksViews||0} <span style="font-size:0.8rem; font-weight:400; color:var(--muted-foreground);">${r.t(`ui.opened`)}</span></div>
            <div style="font-size:0.75rem; color:#a855f7; font-weight:600;">${r.t(`ui.hourshSpent`,{hours:o.booksHours||0})}</div>
          </a>
        </div>
      `,2:()=>`
        <div class="bento-volumes-grid">
          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${r.t(`ui.viewingVolumeActivity`)}</div>
                <div class="card-subtitle">${r.t(`ui.hoursWatchedOverTimeByMedia`)}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:350px;">
              <canvas id="chart-composed-trend"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${r.t(`dashboard.categoryBreakdown`)||`Répartition par catégorie`}</div>
                <div class="card-subtitle">${r.t(`ui.totalViewingByCategory`)}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:350px;">
              <canvas id="chart-category-pie"></canvas>
            </div>
          </div>
        </div>
      `,3:()=>`
        <div class="chart-card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">${r.t(`dashboard.libraryPlays`)||`Lectures quotidiennes par bibliothèque`}</div>
              <div class="card-subtitle">${r.t(`ui.dailySessionsStartedByContentType`)}</div>
            </div>
          </div>
          <div class="chart-wrap" style="height:320px;">
            <canvas id="chart-library-plays"></canvas>
          </div>
        </div>
      `,4:()=>`
        <div class="card">
          <div class="card-header">
            <div class="card-title-group" style="display:flex; flex-direction:row; justify-content:space-between; align-items:center; width:100%; flex-wrap:wrap; gap:0.5rem;">
              <div>
                <div class="card-title">${r.t(`charts.yearlyActivity`)||`📅 Carte thermique d'activité annuelle`}</div>
                <div class="card-subtitle" id="dash-heatmap-summary">${r.t(`ui.sessionsRecordedOverTheYear`)}</div>
              </div>
              <div style="display:flex; align-items:center; gap:0.5rem;">
                <button class="btn btn-secondary btn-sm" id="btn-heatmap-prev-year">◀</button>
                <span class="app-chip font-bold" id="heatmap-current-year" style="min-width:60px; text-align:center;">${G}</span>
                <button class="btn btn-secondary btn-sm" id="btn-heatmap-next-year">▶</button>
              </div>
            </div>
            <div style="display:flex; gap:0.4rem; margin-top:0.6rem; flex-wrap:wrap;" id="dash-heatmap-lib-filters">
              ${[`_total`,...a.yearlyHeatmap?.libraryTypes||[]].map(e=>`<button class="time-pill-btn ${K===e?`active`:``}" data-lib="${n.escapeHtml(e)}">${n.escapeHtml(e===`_total`?r.t(`common.all`):r.t(`common.${{Movie:`movies`,Series:`series`,Audio:`music`,Book:`books`}[e]||e}`)||e)}</button>`).join(``)}
            </div>
          </div>
          <div class="yearly-heatmap-wrapper" id="dash-heatmap-grid-container" style="padding:1rem;">
            <div class="skeleton" style="height:140px;"></div>
          </div>
        </div>
      `,5:()=>`
        <div class="dash-grid-2">
          <div class="card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${r.t(`dashboard.loyalUsers`)||`👥 Utilisateurs les plus fidèles`}</div>
                <div class="card-subtitle">${r.t(`dashboard.loyalUsersDesc`)||`Classement par heures de visionnage sur la période`}</div>
              </div>
            </div>
            <div class="ranking-list" id="dash-top-users-list">
              ${(a.topUsers||[]).length>0?(a.topUsers||[]).slice(0,5).map((e,t)=>`
                <a href="/users/${encodeURIComponent(e.id||e.jellyfinUserId||``)}" data-link class="ranking-item">
                  <span class="ranking-badge">#${t+1}</span>
                  <div class="ranking-name">
                    <span style="font-weight:700;">${n.escapeHtml(e.username)}</span>
                  </div>
                  <span class="ranking-value">${n.formatNumber(e.hours||0)}h</span>
                </a>
              `).join(``):`<div class="text-muted-foreground text-sm" style="padding:1rem;">${r.t(`ui.noRecordedActivity`)}</div>`}
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">${r.t(`dashboard.clientEcosystem`)||`📱 Écosystème des clients`}</div>
                <div class="card-subtitle">${r.t(`dashboard.clientEcosystemDesc`)||`Applications et appareils utilisés pour la lecture`}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:280px;">
              <canvas id="chart-platform-dist"></canvas>
            </div>
          </div>
        </div>
      `,6:()=>`
        <div class="card" id="dash-live-panel">
          <div class="card-header">
            <div class="card-title-group" style="display:flex; flex-direction:row; justify-content:space-between; align-items:center; width:100%;">
              <div>
                <div class="card-title" style="display:flex; align-items:center; gap:0.5rem;">
                  ${window.JellyTrackNavigation.icon(`activity`)}
                  ${r.t(`dashboard.liveStreams`)||`Flux en direct`}
                </div>
                <div class="card-subtitle" id="dash-live-header-info">${r.t(`ui.liveViewOfCurrentPlayback`)}</div>
              </div>
            </div>
          </div>
          <div id="dash-live-streams-body">
            <div class="empty-state text-muted-foreground" style="padding:1.5rem;">${r.t(`ui.loadingStreams`)}</div>
          </div>
        </div>
      `,7:()=>`
        <div class="dash-grid-2">
          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">🕒 ${r.t(`ui.peakHours`)}</div>
                <div class="card-subtitle">${r.t(`ui.sessionsAcrossThe24HoursOf`)}</div>
              </div>
            </div>
            <div id="chart-hourly-active-banner" style="display:none; padding: 0 1.25rem 0.5rem;"></div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-activity-by-hour"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">📅 ${r.t(`ui.activityByDayOfTheWeek`)}</div>
                <div class="card-subtitle">${r.t(`ui.mondayToSundayComparison`)}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-day-of-week"></canvas>
            </div>
          </div>
        </div>
      `,8:()=>`
        <div style="display:grid; grid-template-columns:repeat(auto-fit, minmax(min(100%, 320px), 1fr)); gap:1.25rem;">
          <div class="chart-card" style="grid-column:span 1; min-width:0;">
            <div class="card-header">
              <div class="card-title-group" style="display:flex; flex-direction:row; justify-content:space-between; align-items:center; width:100%;">
                <div>
                  <div class="card-title">📈 ${r.t(`ui.monthlyViewing`)}</div>
                  <div class="card-subtitle">${r.t(`ui.totalHoursPerMonth`)}</div>
                </div>
                <div style="display:flex; align-items:center; gap:0.4rem;">
                  <button class="btn btn-secondary btn-sm" id="btn-monthly-prev-year">◀</button>
                  <span class="app-chip font-bold" id="monthly-current-year">${q}</span>
                  <button class="btn btn-secondary btn-sm" id="btn-monthly-next-year">▶</button>
                </div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-monthly-watch"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">🎯 ${r.t(`dashboard.completionRate`)}</div>
                <div class="card-subtitle">${r.t(`ui.completed90PartialAbandoned15`)}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-completion-ratio"></canvas>
            </div>
          </div>

          <div class="chart-card">
            <div class="card-header">
              <div class="card-title-group">
                <div class="card-title">🖥️ ${r.t(`ui.deviceFamilies`)}</div>
                <div class="card-subtitle">${r.t(`ui.tvWebMobileDesktopOther`)}</div>
              </div>
            </div>
            <div class="chart-wrap" style="height:260px;">
              <canvas id="chart-client-category"></canvas>
            </div>
          </div>
        </div>
      `,9:()=>`
        <div class="chart-card">
          <div class="card-header">
            <div class="card-title-group">
              <div class="card-title">⚡ ${r.t(`ui.simultaneousServerLoad`)}</div>
              <div class="card-subtitle">${r.t(`ui.peaksOfSimultaneousStreamsOverTime`)}</div>
            </div>
          </div>
          <div class="chart-wrap" style="height:280px;">
            <canvas id="chart-server-load"></canvas>
          </div>
        </div>
      `};window.JellyTrackUI.disposeDashboardKpis(),e.innerHTML=Y.map((e,t)=>`
      <div class="draggable-block-wrapper ${B?`is-editing`:``}" data-block-id="${e}">
        ${B?`
          <div class="draggable-block-controls">
            <button class="draggable-move-btn" data-action="up" data-index="${t}" ${t===0?`disabled`:``} title="Monter">▲</button>
            <button class="draggable-move-btn" data-action="down" data-index="${t}" ${t===Y.length-1?`disabled`:``} title="Descendre">▼</button>
          </div>
        `:``}
        ${s[e]?s[e]():``}
      </div>
    `).join(``);let c=e.querySelector(`[data-block-id="0"]`);c&&window.JellyTrackUI.dashboardKpis(c,{data:a,activeStreamsCount:t.activeStreamsCount||0,currentTimeRange:x,locale:t.locale,t:r.t.bind(r),icon:window.JellyTrackNavigation.icon,formatNumber:n.formatNumber,historyURL:N}),Object.entries({"chart-composed-trend":`volumeHistory`,"chart-category-pie":`categoryBreakdown`,"chart-library-plays":`libraryPlays`,"chart-platform-dist":`clientEcosystem`,"chart-activity-by-hour":`hourlyActivity`,"chart-day-of-week":`dayOfWeekActivity`,"chart-monthly-watch":`monthlyTime`,"chart-completion-ratio":`completionRate`,"chart-client-category":`clientFamilies`,"chart-server-load":`serverLoad`}).forEach(([t,n])=>{let i=e.querySelector(`#${t}`)?.closest(`.chart-card`);i&&(i.querySelector(`.card-title`).textContent=r.t(`dashboard.${n}`),i.querySelector(`.card-subtitle`).textContent=r.t(`dashboard.${n}Desc`))}),e.querySelectorAll(`[data-block-id="1"] .breadcrumb-card`).forEach((e,t)=>{let i=[`movies`,`series`,`music`,`books`][t],a=[`moviesWatched`,`seriesWatched`,`musicListened`,`booksSpent`][t];e.children[0].querySelector(`span`).textContent=r.t(`dashboard.${i}Card`),e.children[1].querySelector(`span`).textContent=r.t(`dashboard.${[`moviesViews`,`seriesPlays`,`musicTitles`,`booksOpened`][t]}`),e.children[2].textContent=`${n.formatNumber(o[`${i===`movies`?`movie`:i}Hours`]||0)}h ${r.t(`dashboard.${a}`)}`}),B&&e.querySelectorAll(`.draggable-move-btn`).forEach(e=>{e.addEventListener(`click`,()=>{let t=e.getAttribute(`data-action`),n=parseInt(e.getAttribute(`data-index`),10),r=t===`up`?n-1:n+1;if(r>=0&&r<Y.length){let e=Y[n];Y[n]=Y[r],Y[r]=e,localStorage.setItem(`JellyTrack-dashboard-order`,JSON.stringify(Y)),ce()}})}),le(),ae(),Q(),de()},le=()=>{if(!Z)return;let e=Z;if(document.getElementById(`chart-composed-trend`)){if(e.trendData&&e.trendData.length>0){let t=e.trendData.map(e=>e.time),n=[{label:r.t(`charts.movies`)+` (h)`,data:e.trendData.map(e=>e.movieVolume||0),color:`#38bdf8`},{label:r.t(`charts.series`)+` (h)`,data:e.trendData.map(e=>e.seriesVolume||0),color:`#22c55e`},{label:r.t(`charts.music`)+` (h)`,data:e.trendData.map(e=>e.musicVolume||0),color:`#f59e0b`},{label:r.t(`charts.books`)+` (h)`,data:e.trendData.map(e=>e.booksVolume||0),color:`#a855f7`}];f.renderMultiLine(`chart-composed-trend`,t,n,{isHours:!0})}else f.showEmpty(`chart-composed-trend`,r.t(`ui.noTrendAvailable`))}if(document.getElementById(`chart-category-pie`)){if(e.categoryPieData&&e.categoryPieData.some(e=>(e.value||0)>0)){let t={movies:r.t(`media.movies`)||`Films`,series:r.t(`media.series`)||`Séries`,music:r.t(`media.music`)||`Musique`,books:r.t(`media.books`)||`Livres`,Movie:r.t(`media.movies`)||`Films`,Series:r.t(`media.series`)||`Séries`,Audio:r.t(`media.music`)||`Musique`,Book:r.t(`media.books`)||`Livres`},n={movies:`Movie`,series:`Episode`,music:`Audio`,books:`AudioBook`,Movie:`Movie`,Series:`Episode`,Audio:`Audio`,Book:`AudioBook`},i=e.categoryPieData.map(e=>t[e.name]||e.name),a=e.categoryPieData.map(e=>e.value);f.renderDoughnut(`chart-category-pie`,i,a,{isHours:!0,colors:[`#38bdf8`,`#22c55e`,`#f59e0b`,`#a855f7`],onClick:t=>{let r=e.categoryPieData[t],i=r?r.name:``,a=n[i]||`Movie`;o.navigate(N(`type=${a}`))}})}else f.showEmpty(`chart-category-pie`,r.t(`ui.noPlaysInThisPeriod`))}if(document.getElementById(`chart-library-plays`)){if(e.trendData&&e.trendData.length>0){let t=e.trendData.map(e=>e.time),n=[{label:r.t(`charts.movies`),data:e.trendData.map(e=>e.moviePlays||0),color:`#3b82f6`},{label:r.t(`charts.series`),data:e.trendData.map(e=>e.seriesPlays||0),color:`#22c55e`},{label:r.t(`charts.music`),data:e.trendData.map(e=>e.musicPlays||0),color:`#eab308`},{label:r.t(`charts.books`),data:e.trendData.map(e=>e.booksPlays||0),color:`#a855f7`},{label:r.t(`ui.totalPlays`),data:e.trendData.map(e=>e.totalViews||0),color:`#94a3b8`}];f.renderMultiLine(`chart-library-plays`,t,n,{isHours:!1})}else f.showEmpty(`chart-library-plays`,r.t(`ui.noRecordedPlays`))}if(document.getElementById(`chart-platform-dist`)){if(e.platformChartData&&e.platformChartData.some(e=>(e.value||0)>0)){let t=e.platformChartData.map(e=>e.name),n=e.platformChartData.map(e=>e.value);f.renderDoughnut(`chart-platform-dist`,t,n,{isHours:!1,onClick:(e,t)=>o.navigate(N(`client=${encodeURIComponent(t)}`))})}else f.showEmpty(`chart-platform-dist`,r.t(`ui.noPlatformDetected`))}if(document.getElementById(`chart-activity-by-hour`)){if(e.hourlyChartData&&e.hourlyChartData.length>0){let t=e.hourlyChartData.map(e=>e.hour),n=e.hourlyChartData.map(e=>Number(e.count||e.value||0)),i=Math.max(...n,0),a=n.filter(e=>Number.isFinite(e)),s=a.length>0?Math.round(a.reduce((e,t)=>e+t,0)/a.length):0,c=n.map(e=>e===i&&i>0?`#f97316`:`#38bdf8`),l=document.getElementById(`chart-hourly-active-banner`);f.renderBar(`chart-activity-by-hour`,t,n,{backgroundColors:c,label:`Sessions`,onClick:(e,t,i)=>{let a=i===void 0?n[e]:i,c=a-s,u=c>=0?`+`:``,d=t.split(`:`)[0];l?(l.style.display=`block`,l.innerHTML=`
              <div class="active-hour-banner">
                <div style="display:flex; align-items:center; gap:0.5rem; flex-wrap:wrap;">
                  <span style="font-weight:700; color:#22d3ee;">${t}</span>
                  <span>${a} ${r.t(`charts.sessions`)||`sessions`}</span>
                  <span style="color:var(--muted-foreground); font-size:0.75rem;">(${u}${c} vs moy. ${s})</span>
                </div>
                <div style="display:flex; align-items:center; gap:0.5rem; margin-left:auto;">
                  <a href="${N(`hour=${d}`)}" data-link class="btn btn-secondary btn-sm" style="padding:0.2rem 0.6rem; font-size:0.75rem; text-decoration:none;">
                    Voir les logs ↗
                  </a>
                  <button type="button" class="btn btn-secondary btn-sm" style="padding:0.15rem 0.45rem; font-size:0.75rem;" data-dismiss="chart-hourly-active-banner">×</button>
                </div>
              </div>
            `):o.navigate(N(`hour=${d}`))}})}else f.showEmpty(`chart-activity-by-hour`,r.t(`ui.noHourlyActivity`))}if(document.getElementById(`chart-day-of-week`)){let[t,...i]=n.weekdays(),a=[`Lun`,`Mar`,`Mer`,`Jeu`,`Ven`,`Sam`,`Dim`],o=new Map;e.dayOfWeekChartData&&e.dayOfWeekChartData.length>0&&e.dayOfWeekChartData.forEach(e=>{let t=(e.day||``).trim(),n=t.substring(0,3);o.set(n,Number(e.count||0)),o.set(t,Number(e.count||0))});let s=a.map(e=>o.get(e)||0),c=Math.max(...s,0),l=s.map(e=>e===c&&c>0?`#ea580c`:`#059669`);f.renderBar(`chart-day-of-week`,[...i,t],s,{backgroundColors:l,label:r.t(`charts.sessions`)})}if(ue(),document.getElementById(`chart-completion-ratio`)){if(e.completionData&&e.completionData.some(e=>(e.value||0)>0)){let t={completed:r.t(`dashboard.completed`)||`Terminé`,partial:r.t(`dashboard.partial`)||`Partiel`,abandoned:r.t(`dashboard.abandoned`)||`Abandonné`},n={completed:`#22c55e`,partial:`#f59e0b`,abandoned:`#ef4444`},i=e.completionData.map(e=>t[e.name]||e.name),a=e.completionData.map(e=>e.value),o=e.completionData.map(e=>n[e.name]||`#94a3b8`);f.renderDoughnut(`chart-completion-ratio`,i,a,{colors:o,isHours:!1})}else f.showEmpty(`chart-completion-ratio`,r.t(`ui.noCompletionData`))}if(document.getElementById(`chart-client-category`)){if(e.clientCategoryData&&e.clientCategoryData.some(e=>(e.count||0)>0)){let t=e.clientCategoryData.map(e=>e.category===`Autre`?r.t(`ui.other`):e.category),n=e.clientCategoryData.map(e=>e.count),i={TV:`#6366f1`,Web:`#3b82f6`,Mobile:`#22c55e`,Desktop:`#f59e0b`},a=e.clientCategoryData.map(e=>i[e.category]||`#71717a`);f.renderHorizontalBar(`chart-client-category`,t,n,{backgroundColors:a,label:`Sessions`})}else f.showEmpty(`chart-client-category`,r.t(`ui.noDeviceType`))}if(document.getElementById(`chart-server-load`)){if(e.serverLoadData&&e.serverLoadData.length>0){let t=e.serverLoadData.map(e=>e.time),n=[{label:r.t(`ui.maxSimultaneousStreams`),data:e.serverLoadData.map(e=>e.peakStreams||0),color:`#ec4899`,fill:!0}];f.renderMultiLine(`chart-server-load`,t,n,{isHours:!1})}else f.showEmpty(`chart-server-load`,r.t(`ui.noSimultaneousPeak`))}},ue=()=>{if(!document.getElementById(`chart-monthly-watch`))return;let e=new Map;Z&&Z.monthlyWatchData&&Z.monthlyWatchData.forEach(t=>e.set(t.month,t.hours));let t=[];for(let n=0;n<12;n++)t.push(e.get(`${q}_${n}`)||0);let r=Math.max(...t,0),i=t.map(e=>e===r&&r>0?`#f97316`:`#38bdf8`);f.renderBar(`chart-monthly-watch`,n.months(),t,{backgroundColors:i,isHours:!0,onClick:e=>{let t=String(e+1).padStart(2,`0`),n=new Date(Date.UTC(q,e+1,0)).toISOString().slice(0,10);o.navigate(N(`dateFrom=${q}-${t}-01&dateTo=${n}`))}})},Q=()=>{let e=document.getElementById(`dash-heatmap-grid-container`);if(!e||!Z||!Z.yearlyHeatmap)return;let t=Z.yearlyHeatmap,a=t.dataByType||t.heatmapDataByType||{},s=a[K]||a._total||[],c=new Map,l=0;s.forEach(e=>{c.set(e.date,e.count),e.date.startsWith(String(G))&&(l+=e.count)});let u=document.getElementById(`dash-heatmap-summary`);u&&(u.textContent=r.t(`ui.countSessionsRecordedInYear`,{count:l,year:G}));let f=Array.from(c.values()).filter(e=>e>0),p=f.length>0?f.reduce((e,t)=>e+t,0)/f.length:0,m=f.length>0?Math.max(...f):0,h=e=>!e||e<=0?0:p<=0?1:e<=p?e/p<.5?1:2:m<=p||(e-p)/(m-p)<.45?3:4,g=new Date(Date.UTC(G,0,1)),_=new Date(g),v=(_.getUTCDay()+6)%7;_.setUTCDate(_.getUTCDate()-v);let y=(Date.UTC(G+1,0,1)-Date.UTC(G,0,1))/864e5,b=Math.ceil((y+v)/7),x=n.months(),S=-1,C=[];for(let e=0;e<b;e++){let t=new Date(_);t.setUTCDate(t.getUTCDate()+e*7);let n=t.getUTCMonth();t.getUTCFullYear()===G&&n!==S&&(C.push({col:e,name:x[n]}),S=n)}let w=`<table class="activity-calendar-table"><thead><tr><th style="width:18px;"></th>`,T=0;for(let e=0;e<b;e++)if(T<C.length&&C[T].col===e){let t=(T+1<C.length?C[T+1].col:b)-e;w+=`<th colspan="${t}" style="font-size:0.65rem; color:var(--muted-foreground); text-align:left; font-weight:600; padding-bottom:3px;">${C[T].name}</th>`,e+=t-1,T++}else w+=`<th></th>`;w+=`</tr></thead><tbody>`;let[E,...D]=n.weekdays(`narrow`),O=[...D,E];for(let e=0;e<7;e++){w+=`<tr>`,w+=`<td style="font-size:0.68rem; color:var(--muted-foreground); padding-right:6px; font-weight:600;">${O[e]}</td>`;let t=new Date(_);t.setUTCDate(t.getUTCDate()+e);for(let e=0;e<b;e++){let e=t.toISOString().split(`T`)[0],n=t.getUTCFullYear()===G,i=n&&c.get(e)||0,a=n?h(i):0;w+=`
          <td>
            <div class="activity-calendar-cell cal-lvl-${a}" role="button" tabindex="0"
                 title="${e}: ${i} ${r.t(`charts.sessions`)}"
                 data-date="${e}"
                 data-count="${i}"
                 style="${n?``:`opacity:0.2;`}">
            </div>
          </td>
        `,t.setUTCDate(t.getUTCDate()+7)}w+=`</tr>`}w+=`</tbody></table>`,w+=`
      <div class="heatmap-legend">
        <span>${r.t(`charts.less`)||`Moins`}</span>
        <span class="activity-calendar-cell cal-lvl-0" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-1" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-2" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-3" style="display:inline-block;"></span>
        <span class="activity-calendar-cell cal-lvl-4" style="display:inline-block;"></span>
        <span>${r.t(`charts.more`)||`Plus`}</span>
      </div>
    `,e.innerHTML=w,e.querySelectorAll(`.activity-calendar-cell`).forEach(e=>{e.addEventListener(`keydown`,t=>{(t.key===`Enter`||t.key===` `)&&(t.preventDefault(),e.click())}),e.addEventListener(`click`,async()=>{let t=e.getAttribute(`data-date`),a=parseInt(e.getAttribute(`data-count`),10)||0;if(a!==0)try{let e=(await i.getJSON(P(`date=${t}`,!0))).sessions||[];d.showAction({title:r.t(`ui.sessionsOnDateCountPlays`,{date:t,count:a}),bodyHtml:e.length>0?`
              <div class="ranking-list" style="max-height:360px; overflow-y:auto;">
                ${e.map(e=>`
                  <div class="ranking-item">
                    <span class="ranking-badge">▶</span>
                    <div class="ranking-name">
                      <b>${n.escapeHtml(e.username)}</b> — ${n.escapeHtml(e.mediaTitle)}
                      <div class="text-xs text-muted-foreground">${e.durationMin||0} min • ${n.escapeHtml(e.clientName||`Client`)}</div>
                    </div>
                  </div>
                `).join(``)}
              </div>
            `:`<p class="text-muted-foreground">${r.t(`ui.noDetailsForThisDate`)}</p>`,cancelText:r.t(`ui.close`),confirmText:r.t(`ui.viewFullLogs`),onConfirm:()=>o.navigate(N(`dateFrom=${t}&dateTo=${t}`))})}catch{}})})},de=()=>{let e=document.getElementById(`btn-toggle-draggable-edit`),t=document.getElementById(`draggable-edit-label`);e&&(e.onclick=()=>{B=!B,t&&(t.textContent=B?r.t(`draggable.finishEdit`)||`Terminer`:r.t(`draggable.editOrder`)||`Modifier l'ordre`),e.classList.toggle(`btn-primary`,B),e.classList.toggle(`btn-secondary`,!B),ce()});let n=document.getElementById(`btn-heatmap-prev-year`),i=document.getElementById(`btn-heatmap-next-year`),a=document.getElementById(`heatmap-current-year`);n&&(n.onclick=()=>{G--,a&&(a.textContent=G),Q()}),i&&(i.onclick=()=>{G++,a&&(a.textContent=G),Q()}),document.querySelectorAll(`#dash-heatmap-lib-filters .time-pill-btn`).forEach(e=>{e.onclick=()=>{document.querySelectorAll(`#dash-heatmap-lib-filters .time-pill-btn`).forEach(e=>e.classList.remove(`active`)),e.classList.add(`active`),K=e.getAttribute(`data-lib`)||`_total`,Q()}});let o=document.getElementById(`btn-monthly-prev-year`),s=document.getElementById(`btn-monthly-next-year`),c=document.getElementById(`monthly-current-year`);o&&(o.onclick=()=>{q--,c&&(c.textContent=q),ue()}),s&&(s.onclick=()=>{q++,c&&(c.textContent=q),ue()})};document.querySelectorAll(`#dashboard-tablist .dash-tab-btn`).forEach(e=>{e.addEventListener(`click`,()=>{document.querySelectorAll(`#dashboard-tablist .dash-tab-btn`).forEach(e=>e.classList.remove(`active`)),e.classList.add(`active`),V=e.getAttribute(`data-tab`),document.getElementById(`tab-content-overview`)?.classList.toggle(`hidden`,V!==`overview`),document.getElementById(`tab-content-analytics`)?.classList.toggle(`hidden`,V!==`analytics`),document.getElementById(`tab-content-network`)?.classList.toggle(`hidden`,V!==`network`),V===`overview`?le():V===`analytics`?R():V===`network`&&z()})});let $=async()=>{document.getElementById(`dash-time-select`).value=x;let e=F();await window.JellyTrackUI.history(window.location.pathname+`?`+e.toString(),!0),se(),V===`analytics`&&R(),V===`network`&&z()};document.getElementById(`dash-time-select`).addEventListener(`change`,e=>{let t=e.target.value;e.target.value=x,document.querySelector(`#dash-time-range [data-range="${t}"]`)?.click()}),document.querySelectorAll(`#dash-time-range .time-pill-btn`).forEach(e=>{e.addEventListener(`click`,()=>{e.dataset.range===`custom`?d.showAction({title:r.t(`timeRange.custom`)||`Dates personnalisées`,bodyHtml:`<div class="form-group"><label for="dash-custom-from">${r.t(`common.from`)||`Du`}</label><input id="dash-custom-from" class="form-input" type="date" value="${n.escapeHtml(S)}"></div><div class="form-group"><label for="dash-custom-to">${r.t(`common.to`)||`Au`}</label><input id="dash-custom-to" class="form-input" type="date" value="${n.escapeHtml(C)}"></div>`,confirmText:r.t(`common.apply`)||`Appliquer`,onConfirm:()=>{let t=document.getElementById(`dash-custom-from`).value,n=document.getElementById(`dash-custom-to`).value;if(!t||!n||t>n)return s.error(r.t(`ui.chooseAStartDateAndA`)),!1;S=t,C=n,x=`custom`,document.querySelectorAll(`#dash-time-range .time-pill-btn`).forEach(t=>t.classList.toggle(`active`,t===e)),$()}}):(document.querySelectorAll(`#dash-time-range .time-pill-btn`).forEach(e=>e.classList.remove(`active`)),e.classList.add(`active`),x=e.getAttribute(`data-range`)||`7d`,$())})}),document.querySelectorAll(`#dash-media-filter .header-filter-btn`).forEach(e=>{e.addEventListener(`click`,()=>{let t=A(e.dataset.type),n=[`Movie`,`Series`,`MusicAlbum`,`Book`];D=t?T||D.length===0?n.filter(e=>e!==t):D.includes(t)?D.filter(e=>e!==t):[...D,t]:[],D.length>=n.length&&(D=[]),T=``,j(),$()})});let et=document.getElementById(`btn-refresh-dashboard`);et&&et.addEventListener(`click`,()=>{ne(),re(),X(),$(),s.info(r.t(`ui.dataRefreshed`))}),document.querySelectorAll(`#dash-time-range .time-pill-btn`).forEach(e=>e.classList.toggle(`active`,e.dataset.range===x)),document.getElementById(`dash-time-select`).value=x,j(),M(),await Promise.all([te(),ne(),re(),X(),se()]),m.aborted||ie()}async function f(e){let{State:t,Utils:n,I18n:r,API:i,Modal:a}=e,o=document.getElementById(`app-main`),s=t.pageController.signal,c=(e,t)=>r.t(`newsletter.${e}`)||t,l=n.escapeHtml,u=e=>r.t({Movie:`common.movie`,Series:`common.seriesSingular`,Season:`common.season`,Episode:`common.episode`,MusicAlbum:`common.album`,Audio:`common.track`,Track:`common.track`,Book:`common.book`,AudioBook:`common.audiobook`}[e]||``)||e,d=e=>window.JellyTrackNavigation.icon(e===`play`?`playCircle`:e);o.innerHTML=`<div class="newsletter-recovery">${window.JellyTrackNavigation.mediaTabs(``)}<div class="newsletter-loading skeleton" style="height:500px"></div></div>`;try{let e=await i.getJSON(`/api/newsletter`);if(s.aborted)return;let f=e.topMedia||[],p=e.topUsers||[],m=p[0],h=Math.round(Number(e.totalHours)||0),g=e=>new Date(e).toLocaleDateString(t.locale,{day:`2-digit`,month:`short`,year:`numeric`}),_=e.startDate&&e.endDate?`${g(e.startDate)} – ${g(e.endDate)}`:e.dateRange||``,v=e=>{let t=new URLSearchParams({itemId:e.jellyfinMediaId||e.jellyfinId||``,type:`Primary`,maxWidth:`160`,fallback:`none`});return e.serverId&&t.set(`serverId`,e.serverId),e.jellyfinMediaId||e.jellyfinId?`<img src="/api/jellyfin/image?${l(t.toString())}" alt="${l(e.title)}" loading="lazy" data-hide-on-error>`:``};o.innerHTML=`
      <div class="newsletter-recovery">
        ${window.JellyTrackNavigation.mediaTabs(``)}
        <article class="rewind-card">
          <header class="rewind-hero"><span class="rewind-sparkles" aria-hidden="true">${d(`sparkles`)}</span><h1>JellyTrack Rewind</h1><p>${c(`monthlyRecap`,r.t(`newsletter.monthlyRecap`))}</p><time>${l(_)}</time></header>
          <div class="rewind-content">
            <div class="rewind-metrics">
              <div class="rewind-metric"><span aria-hidden="true">${d(`clock`)}</span><strong class="metric-glow-emerald">${n.formatNumber(h)}h</strong><p>${c(`hoursWatched`,r.t(`newsletter.hoursWatched`))}</p></div>
              <div class="rewind-metric"><span aria-hidden="true">${d(`play`)}</span><strong class="metric-glow-blue">${n.formatNumber(e.totalPlays||0)}</strong><p>${c(`totalPlays`,r.t(`ui.totalPlays`))}</p></div>
            </div>
            <section class="rewind-podium"><h2>${d(`trophy`)} ${c(`videoPodium`,r.t(`newsletter.videoPodium`))}</h2>
              ${f.slice(0,3).map((e,t)=>`<div class="rewind-podium-item"><strong class="rewind-rank">${t+1}</strong><div class="rewind-poster">${v(e)}</div><div class="rewind-media-title"><h3>${l(e.title)}</h3><p>${l(u(e.type))}</p></div><strong class="metric-glow-emerald">${Number(e.hours||0).toFixed(1)}h</strong></div>`).join(``)||`<p class="text-muted-foreground">${r.t(`common.noData`)}</p>`}
            </section>
            ${m?`<section class="rewind-viewer"><span class="rewind-viewer-icon" aria-hidden="true">${d(`users`)}</span><div><p>${c(`bestViewer`,r.t(`ui.bestViewer`))}</p><h2>${l(m.username)}</h2></div><div class="rewind-viewer-hours"><strong class="metric-glow-violet">${Math.round(m.hours||0)}h</strong><p>${c(`hoursWatched`,r.t(`newsletter.hoursWatched`))}</p></div></section>`:``}
          </div>
        </article>
        <div class="rewind-actions"><button class="btn btn-primary" id="btn-download-rewind">${d(`download`)} ${r.t(`ui.downloadInfographicPng`)}</button><button class="btn btn-secondary" id="btn-post-discord">${d(`send`)} ${r.t(`ui.postToDiscord`)}</button></div>
        <p id="rewind-result" role="status" aria-live="polite"></p>
        ${f.length>3||p.length>1?`<details class="rewind-complements"><summary>${r.t(`ui.additionalRankings`)}</summary><div class="dash-grid-2"><section><h3>${r.t(`ui.moreMediaThisMonth`)}</h3>${f.slice(3).map(e=>`<div class="newsletter-top-item"><span>${l(e.title)}</span><span>${Number(e.hours||0).toFixed(1)}h · ${e.plays||0} ${r.t(`dashboard.readings`)}</span></div>`).join(``)||`<p>${r.t(`common.noData`)}</p>`}</section><section><h3>${r.t(`ui.moreViewers`)}</h3>${p.slice(1).map(e=>`<div class="newsletter-top-item"><span>${l(e.username)}</span><span>${Number(e.hours||0).toFixed(1)}h</span></div>`).join(``)||`<p>${r.t(`common.noData`)}</p>`}</section></div></details>`:``}
      </div>`;let y=(e,t=!1)=>{let n=document.getElementById(`rewind-result`);n&&(n.textContent=e,n.className=t?`text-danger`:`text-emerald`)};document.getElementById(`btn-download-rewind`).addEventListener(`click`,()=>{let t=document.getElementById(`btn-download-rewind`);t.disabled=!0;try{let t=document.createElement(`canvas`);t.width=1080,t.height=1350;let n=t.getContext(`2d`);if(!n)throw Error(r.t(`ui.cannotGenerateTheInfographic`));let i=n.createLinearGradient(0,0,1080,1350);i.addColorStop(0,`#0f172a`),i.addColorStop(.4,`#1e1b4b`),i.addColorStop(1,`#090d16`),n.fillStyle=i,n.fillRect(0,0,1080,1350);let a=n.createRadialGradient(540,200,10,540,200,450);a.addColorStop(0,`rgba(170,92,195,.4)`),a.addColorStop(1,`transparent`),n.fillStyle=a,n.fillRect(0,0,1080,600);let o=(e,t,r,i,a,o=`left`,s=!1,c)=>{n.fillStyle=a,n.font=`${s?`bold `:``}${i}px system-ui, sans-serif`,n.textAlign=o;let l=String(e);c?n.fillText(l,t,r,c):n.fillText(l,t,r)},s=(e,t,r,i,a=`rgba(30,41,59,.75)`)=>{n.fillStyle=a,n.strokeStyle=`rgba(148,163,184,.2)`,n.lineWidth=2,n.beginPath(),n.roundRect(e,t,r,i,20),n.fill(),n.stroke()};o(`JellyTrack Rewind`,540,150,56,`#fff`,`center`,!0),o(c(`monthlyRecap`,r.t(`ui.last30DaysRecap`)),540,200,28,`#cbd5e1`,`center`,!1,960),o(_,540,240,20,`#94a3b8`,`center`),s(80,310,440,160),s(560,310,440,160),o(`${h}h`,300,390,52,`#34d399`,`center`,!0),o(c(`hoursWatched`,`Watched`),300,435,22,`#94a3b8`,`center`),o(e.totalPlays||0,780,390,52,`#60a5fa`,`center`,!0),o(c(`totalPlays`,`Total plays`),780,435,22,`#94a3b8`,`center`),o(c(`videoPodium`,`Media Podium`),80,540,36,`#fff`,`left`,!0),f.slice(0,3).forEach((e,t)=>{let n=580+t*120;s(80,n,920,100),o(t+1,130,n+65,42,[`#facc15`,`#cbd5e1`,`#d97706`][t],`center`,!0),o(e.title,190,n+47,26,`#f8fafc`,`left`,!0,650),o(u(e.type),190,n+80,20,`#94a3b8`),o(`${Number(e.hours||0).toFixed(1)}h`,960,n+60,28,`#34d399`,`right`,!0)}),m&&(s(80,980,920,140,`rgba(79,70,229,.3)`),o(c(`bestViewer`,`Best viewer`),120,1030,22,`#a5b4fc`),o(m.username,120,1075,36,`#fff`,`left`,!0,650),o(`${Math.round(m.hours||0)}h`,960,1055,44,`#c084fc`,`right`,!0)),o(r.t(`ui.generatedWithJellytrackForJellyfin`),540,1260,18,`#64748b`,`center`);let l=document.createElement(`a`);l.download=`jellytrack_rewind_${new Date().toISOString().slice(0,10)}.png`,l.href=t.toDataURL(`image/png`),l.click(),y(r.t(`ui.infographicDownloaded`))}catch(e){y(e.message,!0)}finally{t.disabled=!1}}),document.getElementById(`btn-post-discord`).addEventListener(`click`,()=>{a.showAction({title:r.t(`ui.postToDiscord`),bodyHtml:`<p>${r.t(`ui.sendThisRecapToTheConfiguredDiscord`)}</p>`,confirmText:r.t(`ui.post`),onConfirm:async()=>{let e=document.getElementById(`btn-post-discord`);if(e?.disabled)return!1;e&&(e.disabled=!0);try{let e=await i.postJSON(`/api/newsletter/discord-post`,{});y(e.message||r.t(`ui.recapPostedToDiscord`))}catch(e){return y(e.message,!0),!1}finally{e&&!s.aborted&&(e.disabled=!1)}}})})}catch(e){s.aborted||(o.innerHTML=`<div class="empty-state" role="alert">${l(e.message)}</div>`)}}async function p(e,t){let{State:n,Utils:r,I18n:i,API:a,Router:o,Toast:s}=e,c=document.getElementById(`app-main`),l=n.pageController.signal,u=r.escapeHtml,d=(e,t={})=>i.t(`wrapped.${e}`,t)||e,f=new URLSearchParams(window.location.search),p=Number(f.get(`year`))||new Date().getFullYear(),m=[`Movies`,`TV`,`Music`,`Books`].includes(f.get(`type`))?f.get(`type`):`general`,h=0,g=!1,_,v=()=>{clearTimeout(_),document.body.classList.remove(`wrapped-active`)};n.pageCleanups.push(v),c.innerHTML=`<div class="skeleton" style="height:400px;max-width:680px;margin:2rem auto"></div>`;try{let e=new URLSearchParams({year:String(p)});m!==`general`&&e.set(`type`,m);let v=t===`me`&&f.get(`combined`)===`1`?`/api/me/wrapped`:`/api/wrapped/${encodeURIComponent(t)}`,y=await a.getJSON(`${v}?${e}`);if(l.aborted)return;document.body.classList.add(`wrapped-active`);let b=Number(y.totalSeconds)||0,x=Math.round(b/3600),S=`<p class="wrapped-no-data">${d(`noData`)}</p>`,C=d([`sunday`,`monday`,`tuesday`,`wednesday`,`thursday`,`friday`,`saturday`][y.peakDay??0]),w=y.totalPlays>0?`${y.peakHour??0}h`:`N/A`,T=y.topGenres||[],E=T[0]?.name||d(`unknown`),D=e=>{let t=Number(e)||0;return t>=3600?`${Math.floor(t/3600)}h ${Math.round(t%3600/60)}m`:`${Math.round(t/60)}m`},O=e=>e?.length?`<ol class="wrapped-ranked">${e.slice(0,5).map((t,n)=>`<li><i class="wrapped-rank-bar" aria-hidden="true" style="width:${Math.round(Number(t.seconds??Number(t.hours||0)*3600)/Math.max(1,Number(e[0].seconds??Number(e[0].hours||0)*3600))*100)}%"></i><b>${n+1}</b><span>${u(t.title)}${y.multiServer&&t.serverId?` — ${u((y.accounts||[]).find(e=>e.serverId===t.serverId)?.serverName||t.serverId)}`:``}</span><small>${D(t.seconds??Number(t.hours||0)*3600)}</small></li>`).join(``)}</ol>`:S,k=[],A=(e,t,n,r,i)=>k.push({title:e,subtitle:t,icon:n,content:r,theme:i});A(`JellyTrack Wrapped ${y.year||p}`,d(`introSubtitle`,{username:y.username}),`play`,`<p>${d(`introContent`)}</p><button class="btn btn-secondary wrapped-customize" data-wrapped-config>${window.JellyTrackNavigation.icon(`filter`)} ${d(`customize`)}</button>`,`purple`),A(d(`totalTimeTitle`),d(`totalTimeSubtitle`),`clock`,`<strong class="wrapped-number">${r.formatNumber(x)}</strong><p>${d(`hours`)} ${d(`streaming`)}</p><p>${d(`acrossSessions`,{count:y.totalPlays||0})}</p>`,`emerald`),x>=24&&A(d(`totalTimeDays`,{days:Math.floor(x/24),hours:x%24}),d(`totalTimeDaysDesc`),`date`,`<div class="wrapped-days-clock" aria-hidden="true"><i></i><span>${window.JellyTrackNavigation.icon(`clock`)}</span></div>`,`cyan`);let j=y.monthlyHours||[],M=Math.max(0,...j.map(e=>Number(e.hours)||0));A(d(`monthlyTitle`),d(`monthlySubtitle`),`chart`,j.length?`<div class="wrapped-months">${j.map(e=>`<div><span style="height:${M>0?Math.max(0,Number(e.hours)/M*100):0}%"><small>${Number(e.hours||0).toFixed(1)}h</small></span><b>${d(e.name)}</b></div>`).join(``)}</div>${M>0?`<p>${d(`bestMonth`,{name:d(j.find(e=>Number(e.hours)===M)?.name||`jan`),hours:M.toFixed(1)})}</p>`:S}`:S,`fuchsia`),A(d(`peakTitle`),d(`peakSubtitle`),`trending`,`<strong class="wrapped-number">${w}</strong><p>${y.totalPlays>0?u(d(`peakContent`,{bold:``,hour:w,count:y.peakHourSessions??y.hourCounts?.[y.peakHour]??0})):d(`noData`)}</p>`,`orange`),y.topDevice&&y.topDevice!==`N/A`&&A(d(`topDevice`),d(`topDeviceDesc`,{device:y.topDevice}),`headphones`,`<strong class="wrapped-device wrapped-device-card">${u(y.topDevice)}</strong>`,`amber`),A(d(`genresTitle`),d(`genresSubtitle`),`star`,T.length?`<p>${d(`genreFirst`)}</p><strong class="wrapped-device">${u(E)}</strong><ol class="wrapped-genres">${T.map(e=>`<li><span>${u(e.name)}</span><div class="wrapped-genre-track"><i style="width:${Math.round(Number(e.count||0)/Math.max(1,Number(T[0].count||0))*100)}%"></i></div><small>${e.count||0}</small></li>`).join(``)}</ol>`:S,`rose`),A(d(`dayTitle`),d(`daySubtitle`),`date`,y.totalPlays>0?`<strong class="wrapped-device">${C}</strong><p>${d(`dayContent`)}</p>`:S,`amber`),A(d(`pantheonTitle`),d(`pantheonSubtitle`),`star`,O(y.topMedia||y.topMovies),`indigo`),y.topSeries?.length&&A(d(`bingeTitle`),d(`bingeSubtitle`),`tv`,O(y.topSeries),`blue`),(y.topTracks?.length||y.topMusic?.length)&&A(d(`tracksTitle`),d(`tracksSubtitle`),`music`,O(y.topTracks||y.topMusic),`emerald`),y.topArtists?.length&&A(d(`artistsTitle`),d(`artistsSubtitle`),`headphones`,O(y.topArtists),`violet`),y.topAlbums?.length&&A(d(`albumsTitle`),d(`albumsSubtitle`),`star`,O(y.topAlbums),`rose`),[[`movies`,`moviesTitle`,`moviesSubtitle`,`moviesLabel`,`film`,`red`],[`series`,`episodesTitle`,`episodesSubtitle`,`episodesLabel`,`tv`,`blue`],[`music`,`musicTitle`,`musicSubtitle`,`musicLabel`,`music`,`green`],[`books`,`booksTitle`,`booksSubtitle`,`booksLabel`,`book`,`yellow`]].forEach(([e,t,n,r,i,a])=>{let o=y.categories?.[e];o?.totalSeconds>0&&A(d(t),d(n),i,`<strong class="wrapped-number">${Math.round(o.totalSeconds/3600)}</strong><p>${d(`hours`)} ${d(`ofLabel`,{label:d(r)})}</p>${O(o.topMedia)}`,a)});let N=[[`movies`,`🎬`],[`series`,`📺`],[`music`,`🎵`],[`books`,`📚`]].map(([e,t])=>({glyph:t,hours:Math.round(Number(y.categories?.[e]?.totalSeconds||0)/3600)})).filter(e=>e.hours>0);A(d(`shareTitle`),d(`shareSubtitle`),`share`,`<div class="wrapped-share-card"><p class="wrapped-share-year">${u(d(`introTitle`,{year:y.year||p}))}</p><h3>${u(y.username)}</h3><p class="wrapped-share-hours">${x}h ${u(d(`streaming`))}</p><p>${u(d(`genreLabel`,{genre:E}))}</p><p>${u(d(`peakLabel`,{hour:w}))}</p><p>${u(d(`favDayLabel`,{day:C}))}</p>${N.length?`<div class="wrapped-share-categories">${N.map(e=>`<span>${e.glyph} ${e.hours}h</span>`).join(``)}</div>`:``}</div><p class="wrapped-capture-hint">${u(d(`captureScreen`))}</p><button class="btn btn-primary" id="btn-share-wrapped">${i.t(`ui.copySummary`)}</button>`,`share`);let P=e=>{let t=Math.max(0,Math.min(k.length-1,h+e));t!==h&&(h=t,L())},F=()=>{clearTimeout(_),!l.aborted&&!g&&!document.hidden&&h<k.length-1&&(_=setTimeout(()=>P(1),8e3))},I=()=>{g=!0,clearTimeout(_);let e=document.createElement(`div`);e.className=`wrapped-config`,e.setAttribute(`role`,`dialog`),e.setAttribute(`aria-modal`,`true`),e.setAttribute(`aria-label`,d(`customize`));let t=y.availableYears?.length?y.availableYears:[y.year||p];e.innerHTML=`<button class="btn btn-secondary wrapped-config-close" id="wrapped-config-close" aria-label="${i.t(`common.close`)||i.t(`common.close`)}">${window.JellyTrackNavigation.icon(`close`)}</button><div><h2>${d(`customize`)}</h2><label for="wrapped-year">${d(`year`)}</label><select class="form-input" id="wrapped-year">${t.map(e=>`<option value="${e}" ${e===(y.year||p)?`selected`:``}>${e}</option>`).join(``)}</select><fieldset><legend>${d(`type`)}</legend><div class="wrapped-type-buttons">${[[`general`,`all`],[`Movies`,`moviesLabel`],[`Music`,`musicLabel`],[`TV`,`tv`],[`Books`,`booksLabel`]].map(([e,t])=>`<button class="btn ${m===e?`btn-primary`:`btn-secondary`}" data-wrapped-type="${e}" aria-pressed="${m===e}">${d(t)}</button>`).join(``)}</div></fieldset></div>`,c.querySelector(`.wrapped-recovery`).appendChild(e);let n=()=>{g=!1,e.remove(),c.querySelector(`[data-wrapped-config]`)?.focus(),F()};e.querySelector(`#wrapped-config-close`).addEventListener(`click`,n);let r=e=>{let t=new URLSearchParams(window.location.search);for(let[n,r]of Object.entries(e))r===`general`?t.delete(n):t.set(n,r);o.navigate(`${window.location.pathname}?${t}`)};e.querySelector(`#wrapped-year`).addEventListener(`change`,e=>r({year:e.target.value})),e.querySelectorAll(`[data-wrapped-type]`).forEach(e=>e.addEventListener(`click`,()=>r({type:e.dataset.wrappedType}))),e.addEventListener(`keydown`,t=>{if(t.key===`Escape`&&(t.stopPropagation(),n()),t.key===`Tab`){let n=Array.from(e.querySelectorAll(`button, select`)),r=n[0],i=n.at(-1);t.shiftKey&&document.activeElement===r?(t.preventDefault(),i.focus()):!t.shiftKey&&document.activeElement===i&&(t.preventDefault(),r.focus())}}),e.querySelector(`#wrapped-config-close`).focus()},L=()=>{let e=k[h];c.innerHTML=`<section class="wrapped-recovery wrapped-theme-${e.theme}" aria-label="JellyTrack Wrapped ${y.year||p}">
        <div class="wrapped-progress" aria-label="${h+1} / ${k.length}">${k.map((e,t)=>`<span><i class="${t<h?`complete`:t===h?`playing`:``}"></i></span>`).join(``)}</div>
        <div class="wrapped-touch-zones"><button data-wrap-zone="-1" aria-label="${d(`back`)}"></button><button data-wrap-zone="1" aria-label="${d(`next`)}"></button></div>
        <article class="wrapped-slide" aria-live="polite"><span class="wrapped-icon" aria-hidden="true">${window.JellyTrackNavigation.icon(e.icon)}</span><h2>${u(e.subtitle)}</h2><h1>${u(e.title)}</h1><div class="wrapped-slide-content">${e.content}</div></article>
        <nav class="wrapped-controls"><button id="btn-wrap-prev" ${h===0?`disabled`:``}>${window.JellyTrackNavigation.icon(`chevronLeft`)} ${d(`back`)}</button><div><span>${y.year||p} • ${u(m.toUpperCase())}</span><small>${h+1} / ${k.length}</small><button id="wrapped-config-nav">${d(`customize`)}</button></div><button id="btn-wrap-next" ${h===k.length-1?`disabled`:``}>${d(`next`)} ${window.JellyTrackNavigation.icon(`chevronRight`)}</button></nav>
      </section>`,document.getElementById(`btn-wrap-prev`).addEventListener(`click`,()=>P(-1)),document.getElementById(`btn-wrap-next`).addEventListener(`click`,()=>P(1)),c.querySelectorAll(`[data-wrap-zone]`).forEach(e=>e.addEventListener(`click`,()=>P(Number(e.dataset.wrapZone)))),c.querySelectorAll(`[data-wrapped-config], #wrapped-config-nav`).forEach(e=>e.addEventListener(`click`,I)),document.getElementById(`btn-share-wrapped`)?.addEventListener(`click`,async()=>{let e=`JellyTrack Wrapped ${y.year||p} — ${y.username}
${x} ${d(`hours`)} • ${y.totalPlays||0} ${i.t(`dashboard.readings`)}
${E} • ${C}`;try{await navigator.clipboard.writeText(e),s.success(i.t(`ui.summaryCopied`))}catch{s.error(i.t(`ui.cannotCopyTheSummary`))}}),F()},R=e=>{g||e.target.closest(`input, select, textarea, button`)||(e.key===`ArrowRight`?(e.preventDefault(),P(1)):e.key===`ArrowLeft`?(e.preventDefault(),P(-1)):e.key===`Escape`&&o.navigate(`/users/${encodeURIComponent(t)}`))},z=()=>{c.querySelector(`.wrapped-recovery`)?.classList.toggle(`wrapped-paused`,document.hidden),F()};document.addEventListener(`keydown`,R),document.addEventListener(`visibilitychange`,z),n.pageCleanups.push(()=>{document.removeEventListener(`keydown`,R),document.removeEventListener(`visibilitychange`,z)}),L()}catch(e){v(),l.aborted||(c.innerHTML=`<div class="empty-state" role="alert">${u(e.message)}</div>`)}}async function m(e){let{I18n:t,API:n,Router:r,Toast:i}=e,a=document.getElementById(`app-main`);a.innerHTML=`
    <div class="setup-container">
      <div class="setup-card">
        <div class="setup-card-header">
          <div class="setup-icon-box">🔌</div>
          <div>
            <h1 style="font-size: 1.4rem; font-weight: 800; margin: 0;">${t.t(`ui.firstSetup`)}</h1>
            <p style="font-size: 0.84rem; color: var(--muted-foreground); margin: 0.3rem 0 0;">${t.t(`ui.connectYourJellyfinServerToGet`)}</p>
          </div>
        </div>

        <div class="setup-card-body">
          <div id="setup-error" style="display:none; padding: 0.65rem 0.85rem; background: rgba(239,68,68,0.1); border: 1px solid rgba(239,68,68,0.3); border-radius: 0.5rem; font-size: 0.82rem; color: #f87171;"></div>

          <form id="form-setup" style="display: flex; flex-direction: column; gap: 1rem;">
            <div class="form-group" style="margin: 0;">
              <label class="form-label">${t.t(`settings.pluginServerName`)}</label>
              <input type="text" class="form-input" id="setup-name" required value="${t.t(`settings.serverPrimaryLabel`)}">
            </div>

            <div class="form-group" style="margin: 0;">
              <label class="form-label">${t.t(`ui.jellyfinUrl`)}</label>
              <input type="url" class="form-input" id="setup-url" required placeholder="http://192.168.1.50:8096">
              <div style="font-size: 0.74rem; color: var(--muted-foreground); margin-top: 0.3rem;">${t.t(`ui.fullUrlWithThePortE`)}</div>
            </div>

            <div class="form-group" style="margin: 0;">
              <label class="form-label">${t.t(`ui.jellyfinApiKey`)}</label>
              <input type="text" class="form-input" id="setup-api-key" required placeholder="${t.t(`ui.jellyfinDashboardApiKeys`)}">
              <div style="font-size: 0.74rem; color: var(--muted-foreground); margin-top: 0.3rem;">${t.t(`ui.jellyfinDashboardApiKeys`).replaceAll(`>`,`→`)}</div>
            </div>
          </form>
        </div>

        <div class="setup-card-footer">
          <button type="button" class="btn btn-primary" id="btn-setup-submit" style="display: flex; align-items: center; gap: 0.4rem;">
            <span id="setup-btn-text">${t.t(`ui.saveAndSync`)}</span>
            <svg style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5"><path d="M5 12h14M12 5l7 7-7 7"/></svg>
          </button>
        </div>
      </div>
    </div>
  `,document.getElementById(`btn-setup-submit`).addEventListener(`click`,async()=>{let e=document.getElementById(`setup-name`).value.trim(),a=document.getElementById(`setup-url`).value.trim(),o=document.getElementById(`setup-api-key`).value.trim(),s=document.getElementById(`setup-error`),c=document.getElementById(`btn-setup-submit`),l=document.getElementById(`setup-btn-text`);if(!e||!a||!o)s.textContent=t.t(`ui.allFieldsAreRequired`),s.style.display=`block`;else{c.disabled=!0,l&&(l.textContent=t.t(`ui.connecting`)),s.style.display=`none`;try{await n.postJSON(`/api/settings/jellyfin-servers`,{name:e,url:a,apiKey:o,isActive:!0}),i.success(t.t(`ui.jellyfinServerConfigured`)),await n.postJSON(`/api/sync`,{recentOnly:!1}),r.navigate(`/`)}catch(e){s.textContent=e.message,s.style.display=`block`,c.disabled=!1,l&&(l.textContent=t.t(`ui.saveAndSync`))}}})}async function h(e){let{Utils:t,I18n:n,API:r,Toast:i,Modal:a}=e,o=(e,t)=>n.t(e,t),s=t.escapeHtml,c=document.getElementById(`app-main`),l=(e,t,n,r)=>`
    <div class="card" style="margin-bottom:1rem;">
      <div class="card-header"><div class="card-title">${e} ${t}</div></div>
      <p class="text-muted-foreground text-sm" style="margin-bottom:1rem;">${n}</p>
      ${r}
    </div>`,u=(e,t)=>`<button type="button" class="btn btn-secondary btn-sm" id="${e}">${t}</button>`;c.innerHTML=`
    <div class="page-header"><div>
      <h1 class="page-title">${o(`ui.databaseMaintenance`)}</h1>
      <p class="page-subtitle">${o(`ui.occasionalToolsSafeForCompletedPlays`)}</p>
    </div></div>
    ${l(`🧹`,o(`ui.orphanedSessions`),o(`ui.closesPlaysLeftOpenAfterA`),u(`btn-fix-orphans`,o(`ui.closeOrphanedSessions`)))}
    ${l(`👥`,o(`ui.duplicateUsers`),o(`ui.findsAccountsWithTheSameName`),`<div id="duplicates-list">`+u(`btn-check-duplicates`,o(`ui.findDuplicates`))+`</div>`)}
    ${l(`⏱️`,o(`ui.fragmentedPlays`),o(`ui.joinsThePartsOfOneViewing`),u(`btn-consolidate`,o(`ui.joinPlays`)))}
  `;let d=(e,t)=>document.getElementById(e)?.addEventListener(`click`,async({currentTarget:e})=>{e.disabled=!0;try{await t()}catch(e){i.error(e.message)}e.disabled=!1});d(`btn-fix-orphans`,async()=>{await r.postJSON(`/api/admin/integrity-cleanup`,{}),i.success(o(`ui.done`))}),d(`btn-consolidate`,async()=>{await r.postJSON(`/api/admin/consolidate-history`,{mergeWindowMinutes:30}),i.success(o(`ui.done`))});let f=document.getElementById(`duplicates-list`),p=async()=>{let e=(await r.getJSON(`/api/admin/users/duplicates`)).duplicates||[];e.length?(f.innerHTML=e.map((e,t)=>`
      <p style="display:flex; align-items:center; justify-content:space-between; gap:1rem; margin-bottom:0.5rem;">
        <span><b>${s(e.username)}</b> · ${s(e.users[0].serverName)} · ${o(`ui.countAccounts`,{count:e.count})}</span>
        <button type="button" class="btn btn-secondary btn-sm" data-merge="${t}">${o(`ui.merge`)}</button>
      </p>`).join(``),f.querySelectorAll(`[data-merge]`).forEach(t=>t.addEventListener(`click`,()=>{let n=e[Number(t.dataset.merge)];a.showAction({title:o(`ui.duplicateUsers`),bodyHtml:`<p>${o(`ui.mergeTheCountNameAccountsOf`,{count:n.count,name:s(n.username),server:s(n.users[0].serverName)})}</p>`,confirmText:o(`ui.merge`),onConfirm:async()=>{let e=n.users.find(e=>e.isActive)||n.users[0];for(let t of n.users)t.id!==e.id&&await r.postJSON(`/api/admin/users/merge`,{sourceUserId:t.id,targetUserId:e.id});i.success(o(`ui.accountsMerged`)),await p()}})}))):f.textContent=o(`ui.noDuplicateUser`)};d(`btn-check-duplicates`,p)}var g;function _(e){if(!(e?.type===`enter`||e?.type===`goto`&&e.shallow))return g?.()}function v(){let e={navigation:{multiServer:!1,wrappedVisible:!1},user:null,locale:function(){let e=[`fr`,`en`,`de`,`es`,`it`,`nl`,`pl`,`pt-BR`,`ru`,`zh`],t=localStorage.getItem(`jt_locale`);if(e.includes(t))return t;let n=``;try{n=decodeURIComponent(document.cookie.split(`; `).find(e=>e.startsWith(`locale=`))?.slice(7)||``)}catch{}if(e.includes(n))return n;for(let t of navigator.languages||[navigator.language]){let n=String(t||``).toLowerCase(),r=e.find(e=>e.toLowerCase()===n)||e.find(e=>e.toLowerCase().split(`-`)[0]===n.split(`-`)[0]);if(r)return r}return`en`}(),translations:{},fallbackTranslations:{},activeStreamsCount:0,currentPath:window.location.pathname||`/`,pageController:null,pageCleanups:[]},t=window.JellyTrackUI.createI18n(e,()=>window.JellyTrackNavigation.render(),(e,t,n)=>b.navigate(e,t,n)),n=i({State:e,I18n:t}),c=o(t),l=s(t),u=window.JellyTrackUI.createTheme(()=>b.renderCurrent()),_=window.JellyTrackUI.createAPI(e,()=>v.updateUserUI(),e=>b.navigate(e)),v={async checkSession(){try{let t=await fetch(`/api/auth/me`);if(t.ok){e.user=await t.json(),e.user.isAdmin=[`admin`,`super_admin`].includes(String(e.user.role).toLowerCase());try{let t=await fetch(`/api/navigation`);t.ok&&(e.navigation=await t.json())}catch{}return this.updateUserUI(),!0}}catch{}return e.user=null,this.updateUserUI(),!1},updateUserUI(){window.JellyTrackNavigation.render()},async login(t,n,r=!1,i=``){let a=await fetch(`/api/auth/login`,{method:`POST`,headers:{"Content-Type":`application/json`},body:JSON.stringify({username:t,password:n,rememberMe:r,serverId:i})}),o=await a.json();if(!a.ok)throw Error(o.error||`Identifiants invalides`);return e.user=o,e.user.isAdmin=[`admin`,`super_admin`].includes(String(e.user.role).toLowerCase()),await this.checkSession(),o},async logout(){try{await _.request(`/api/auth/logout`,{method:`POST`})}catch{}e.user=null,this.updateUserUI(),b.navigate(`/login?logout=1`)}},y={State:e,Utils:n,I18n:t,API:_,Auth:v,Toast:a,Modal:c,ChartHelper:l,Theme:u,get Router(){return b}},b={init(){document.body.addEventListener(`click`,e=>{if(e.defaultPrevented||e.button!==0||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey)return;let t=e.target.closest(`a[data-link]`);if(t&&t.href&&t.target!==`_blank`&&!t.hasAttribute(`download`)){let n=new URL(t.href);n.origin===window.location.origin&&(e.preventDefault(),this.navigate(n.pathname+n.search))}}),document.body.addEventListener(`click`,t=>{let n=t.target.closest(`[data-stream-action], [data-canned-message], [data-message-timeout], [data-dismiss], [data-attendance-day]`);if(!n)return;let r=n.dataset;if(r.streamAction&&e.user?.isAdmin&&(r.streamAction===`message`&&window.openSendMessageModal?.(r.sessionId,r.userName,r.mediaTitle,r.serverId),r.streamAction===`kill`&&window.confirmKillStream?.(r.sessionId,r.mediaTitle,r.serverId)),r.cannedMessage!==void 0){let e=document.getElementById(`send-msg-text`);e&&(e.value=r.cannedMessage)}if(r.messageTimeout&&window._setMsgTimeout?.(Number(r.messageTimeout)),r.dismiss){let e=document.getElementById(r.dismiss);e&&(e.style.display=`none`)}r.attendanceDay!==void 0&&window.openAttendanceDrilldown?.(Number(r.attendanceDay),Number(r.attendanceHour),r.attendanceName,Number(r.attendanceCount))}),document.body.addEventListener(`keydown`,e=>{(e.key===`Enter`||e.key===` `)&&e.target.matches(`[data-attendance-day]`)&&(e.preventDefault(),e.target.click())}),document.body.addEventListener(`error`,e=>{e.target.matches?.(`img[data-hide-on-error]`)&&(e.target.style.display=`none`)},!0),this.renderCurrent()},async navigate(e,t=!1,n=!1){(n||window.location.pathname+window.location.search!==e)&&await window.JellyTrackUI.history(e,t,!1)},async renderCurrent(){window.JellyTrackUI.disposePage(),e.pageController?.abort(),window.MediaUI?.destroy({ChartHelper:l,Modal:c}),e.pageCleanups.splice(0).forEach(e=>e()),Object.keys(l.instances).forEach(e=>l.destroy(e)),c.closeAction(),e.pageController=new AbortController;let i=document.getElementById(`app-main`);i&&i.replaceWith(i.cloneNode(!1));let o=window.location.pathname||`/`,s=e.currentPath!==o;if(e.currentPath=o,o===`/settings/analytics`){this.navigate(`/media/analysis`,!0);return}if(o===`/settings`||o===`/settings/go-overview`||o===`/settings/go-network`){this.navigate(`/settings/jellyfin`+window.location.search,!0);return}if(o===`/wrapped`){let t=e.user?.jellyfinUserId||e.user?.id;if(t){this.navigate(`/wrapped/`+t,!0);return}}if(window.JellyTrackNavigation.updateRoute(),s&&window.JellyTrackNavigation.closeMobile(),window.JellyTrackNavigation.closeSearch(!1),window.scrollTo(0,0),s&&document.querySelector(`.main-wrapper`).scrollTo(0,0),!e.user&&o!==`/login`&&o!==`/setup/go`){this.navigate(`/login?callbackUrl=`+encodeURIComponent(o+window.location.search),!0);return}if(o!==`/login`&&document.body.classList.remove(`is-auth-page`),e.user&&!e.user.isAdmin&&(o===`/`||o===`/users`||o===`/dashboard`||o===`/logs`||o.startsWith(`/admin/`)||o.startsWith(`/settings`)||o===`/media/analysis`||o===`/newsletter`)){e.user.jellyfinUserId||e.user.id?this.navigate(`/users/me`,!0):document.getElementById(`app-main`).innerHTML=`<div class="empty-state">${t.t(`ui.administratorsOnly`)}</div>`;return}let g=e.pageController.signal;if(o!==`/login`&&o!==`/setup/go`){let e=o===`/accounts`?`accounts`:o.startsWith(`/users/`)?`profile`:o===`/users`?`users`:o.startsWith(`/settings`)?`settings`:o.startsWith(`/admin`)?`admin`:o.startsWith(`/media`)||o===`/recent`?`media-recovery`:o===`/logs`?`history`:o===`/about`?`about-recovery`:null;try{let t=o===`/`||o===`/dashboard`||o.startsWith(`/users/`)||o.startsWith(`/admin`);await Promise.all([...t?[r(`chart.min`)]:[],...e?[r(e)]:[]])}catch(e){g.aborted||(document.getElementById(`app-main`).textContent=e.message);return}if(g.aborted)return}let x=document.getElementById(`app-main`),S={main:x,api:_,utils:n,i18n:t,signal:e.pageController.signal,user:e.user,toast:a,navigate:(e,t=!1)=>b.navigate(e,t),cleanup:t=>e.pageCleanups.push(t)};o===`/accounts`?window.AccountsUI.render(x,{API:_,State:e,Utils:n,I18n:t,Router:b}):o===`/login`?window.JellyTrackUI.login(x,{API:_,Auth:v,I18n:t,Theme:u,State:e,Toast:a,Router:b,icon:e=>window.JellyTrackNavigation.icon(e)}):o===`/setup`?this.navigate(`/`,!0):o===`/setup/go`?m(y):o===`/about`?window.JellyTrackAbout.render(x,{i18n:t,escape:n.escapeHtml,locale:e.locale,version:e.navigation.appVersion}):o===`/newsletter`?f(y):o===`/users`?window.UsersUI.render(x,{API:_,State:e,Utils:n,I18n:t,Router:b,Toast:a}):o.startsWith(`/users/`)?window.ProfileUI.render(x,o.split(`/`)[2],{API:_,State:e,Utils:n,I18n:t,Router:b,Toast:a,Modal:c}):o.startsWith(`/wrapped/`)?p(y,o.split(`/`)[2]):o===`/recent`||o===`/media`||o.startsWith(`/media/`)?window.MediaUI.render(x,o,{API:_,State:e,Utils:n,I18n:t,Router:b,Toast:a,ChartHelper:l,Modal:c}):o===`/logs`?window.JellyTrackHistory.mount({...S,navigation:e.navigation}):o.startsWith(`/settings/`)?window.JellyTrackSettings.mount(S,o.slice(10)):o===`/admin/maintenance`?h(y):o.startsWith(`/admin/`)?window.JellyTrackAdmin.mount(S,o.slice(7)):d(y)}};(e=>{document.readyState===`loading`?document.addEventListener(`DOMContentLoaded`,e,{once:!0}):e()})(async()=>{window.JellyTrackNavigation.init({user:()=>e.user,context:()=>e.navigation,locale:()=>e.locale,t:(e,n)=>t.t(e,n),escape:n.escapeHtml,getJSON:(e,t)=>_.getJSON(e,t),postJSON:(e,t)=>_.postJSON(e,t),navigate:e=>b.navigate(e),refreshContext:async()=>{e.navigation=await _.getJSON(`/api/navigation`)},changeLocale:e=>t.changeLocale(e)}),u.init(),new MutationObserver(()=>window.JellyTrackNavigation.updateTheme()).observe(document.documentElement,{attributes:!0,attributeFilter:[`class`]}),await Promise.all([t.init(),v.checkSession()]);let r=document.getElementById(`select-language`);r&&(r.value=e.locale,r.addEventListener(`change`,e=>{t.changeLocale(e.target.value)}));let i=document.getElementById(`app-sidebar`),o=document.getElementById(`sidebar-collapse-btn`);if(i){try{localStorage.getItem(`jellytrack_sidebar_collapsed`)===`true`&&i.classList.add(`collapsed`)}catch{}o&&o.addEventListener(`click`,()=>{i.classList.toggle(`collapsed`);let e=i.classList.contains(`collapsed`);window.JellyTrackNavigation.closeSearch(!1),window.JellyTrackNavigation.updateRoute();try{localStorage.setItem(`jellytrack_sidebar_collapsed`,e?`true`:`false`)}catch{}})}let s=document.getElementById(`mobile-menu-btn`),c=document.getElementById(`sidebar-backdrop`);s&&i&&s.addEventListener(`click`,()=>{i.classList.contains(`mobile-open`)?window.JellyTrackNavigation.closeMobile():window.JellyTrackNavigation.openMobile()}),c&&i&&c.addEventListener(`click`,()=>{window.JellyTrackNavigation.closeMobile()});let l=document.getElementById(`btn-logout`);l&&l.addEventListener(`click`,()=>v.logout());let d=document.getElementById(`btn-quick-sync`);d&&d.addEventListener(`click`,async()=>{let e=document.getElementById(`sync-icon`);e&&(e.style.animation=`spin 1s linear infinite`);try{await _.postJSON(`/api/sync`,{recentOnly:!0}),a.success(t.t(`ui.jellyfinSyncStarted`)),b.renderCurrent()}catch(e){a.error(e.message)}finally{e&&(e.style.animation=``)}}),document.getElementById(`topbar-live-streams-pill`)?.addEventListener(`click`,()=>{b.navigate(`/`)}),window.JellyTrackNavigation.render(),g=()=>b.renderCurrent(),b.init()})}export{_ as renderCurrentRoute,v as startApplication,r as t};