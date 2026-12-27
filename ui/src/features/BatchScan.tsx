import { ProgressBar } from "../ProgressBar";
import {useEffect,useMemo,useRef,useState} from "react";
import {ArrowRight, ChevronDown, Download} from "lucide-react";
import {getBridge} from "../bridge";
import { t, tWithLiterals } from "../i18n";
import { errorText, gamePathKey, gameRouteLabels } from "../gameIdentity";
import {createBatchQueue} from "./batchProgress";
import type {BatchScanTask,CompatibilityReport,Game,MessageFn} from "../types";
import {Empty,Modal} from "../components";
import {ButtonCount,CountLabel} from "../components/MotionCount";
import {GlassButton} from "../components/GlassControls";
import {LibrarySearch} from "../TextFields";
import {
  GlassDropdownMenu,
  GlassDropdownMenuContent,
  GlassDropdownMenuItem,
  GlassDropdownMenuTrigger,
} from "@/components/liquid-glass/glass-dropdown-menu";
import "./BatchScan.css";

type Row=CompatibilityReport["rows"][number];
type Status=Row["status"];
const statuses:Status[]=["supported","verify","unsupported","error"];
const taskLabel=(id:string)=>id.length>14?id.slice(0,8)+"…":id;
const statusLabel=(status:Status)=>t(status==="supported"?"可配置":status==="verify"?"需要确认":status==="unsupported"?"不支持":"扫描失败");

export function BatchScan({games,onClose,onOpenGame,message}:{games:Game[];onClose:()=>void;onOpenGame?:(dir:string)=>void;message:MessageFn}) {
  const [task,setTask]=useState<BatchScanTask|null>(null);
  const [starting,setStarting]=useState(true);
  const [error,setError]=useState("");
  const [exporting,setExporting]=useState(false);
  const [stopping,setStopping]=useState(false);
  const [generation,setGeneration]=useState(0);
  const [query,setQuery]=useState("");
  const [status,setStatus]=useState<"all"|Status>("all");
  const searchInput=useRef<HTMLInputElement>(null);
  const activeId=useRef<string|null>(null);
  // A scan describes the library as it was when the dialog opened. Background
  // artwork and individual scan results can replace the games array meanwhile.
  const [directories]=useState(()=>games.map(game=>game.dir));
  useEffect(()=>{
    let alive=true;
    activeId.current=null;
    setStarting(true);setStopping(false);setError("");setQuery("");setStatus("all");setTask(null);
    const bridge=getBridge();
    const read=async()=>{
      const result=await bridge.gamesBatchScanState();
      return result.ok ? result.task ?? null : null;
    };
    const queue=createBatchQueue(task=>{
      activeId.current=task.status==="running"?task.id:null;
      setTask(task);
      if(task.status!=="running")setStopping(false);
    },read);
    let unsubscribe=()=>{};
    void (async()=>{
      try{
        unsubscribe=bridge.onBatchScanProgress(queue.receive);
        const existing=generation===0 ? await read() : null;
        if(!alive)return;
        if(existing)queue.start(existing);
        else{
          const result=await bridge.gamesBatchScan(directories);
          if(!alive)return;
          if(!result.ok||!result.task)throw Error(result.message||t("扫描失败"));
          queue.start(result.task);
        }
      }catch(reason){
        queue.close();
        if(alive)setError(errorText(reason));
      }finally{if(alive)setStarting(false);}
    })();
    return()=>{alive=false;activeId.current=null;queue.close();unsubscribe();};
  },[directories,generation]);
  const rescan=()=>{setGeneration(value=>value+1);};
  const stop=async()=>{
    if(!task||task.status!=="running")return;
    setStopping(true);
    try{const result=await getBridge().gamesBatchScanStop(task.id);if(!result.ok&&!result.stopping)throw Error(result.message||t("停止失败"));}
    catch(reason){if(activeId.current===task.id){setError(errorText(reason));setStopping(false);}}
  };
  const exportingLabel=()=>exporting?t("正在导出…"):report&&report.complete===false?t("导出部分报告"):t("导出完整报告");
  const exportReport=async(format:"json"|"csv")=>{
    if(!report)return;
    setExporting(true);
    try{const result=await getBridge().gamesExportScan(report,format);if(!result.ok&&!result.cancelled)throw Error(result.message||t("导出失败"));if(result.ok)message(t("已导出"),"ok");}
    catch(reason){setError(errorText(reason));}
    finally{setExporting(false);}
  };
  const rows=task?.rows||[];
  const total=task?.total??directories.length;
  const report=task?.report??null;
  const running=starting||task?.status==="running";
  const stopped=task?.status==="stopped";
  const counts=useMemo(()=>{
    const next:{all:number}&Record<Status,number>={all:rows.length,supported:0,verify:0,unsupported:0,error:0};
    for(const row of rows)next[row.status]+=1;
    return next;
  },[rows]);
  const needle=query.trim().toLowerCase();
  const gameIndex=useMemo(()=>{
    const byDir=new Map<string,string>();
    const byUniqueName=new Map<string,string|null>();
    for(const game of games){
      byDir.set(gamePathKey(game.dir),game.dir);
      const key=game.name.trim().toLowerCase();
      byUniqueName.set(key,byUniqueName.has(key)?null:game.dir);
    }
    return {byDir,byUniqueName};
  },[games]);
  const indexedRows=useMemo(()=>rows.map((row,index)=>{
    const rawDir=task?.rowDirs?.[index]||"";
    const gameDir=rawDir
      ?(gameIndex.byDir.get(gamePathKey(rawDir))||"")
      :(gameIndex.byUniqueName.get(row.name.trim().toLowerCase())||"");
    return {row,index,gameDir};
  }),[rows,task?.rowDirs,gameIndex]);
  const filtered=useMemo(()=>indexedRows.filter(({row})=>{
    if(status!=="all"&&row.status!==status)return false;
    if(!needle)return true;
    const haystack=[row.name,row.exe,row.api,row.message,...row.routes.flatMap(id=>[id,t(gameRouteLabels[id]||id)])].join(" ").toLowerCase();
    return haystack.includes(needle);
  }),[indexedRows,status,needle]);
  const filtering=status!=="all"||Boolean(needle);
  const showDriver=Boolean(rows.some(row=>row.driverHint));
  const closed=()=>{onClose();};
  const statusButtons=<div className="batch-status-filter" role="group" aria-label={t("按状态筛选")}>
    <ButtonCount value={counts.all}><GlassButton size="sm" variant={status==="all"?"tinted":"clear"} className="px-3! text-xs!" aria-pressed={status==="all"} onClick={()=>setStatus("all")}>{t("全部")} <b><CountLabel/></b></GlassButton></ButtonCount>
    {statuses.map(value=><ButtonCount key={value} value={counts[value]}><GlassButton size="sm" variant={status===value?"tinted":"clear"} className="px-3! text-xs!" data-status={value} aria-pressed={status===value} onClick={()=>setStatus(value)}>{statusLabel(value)} <b><CountLabel/></b></GlassButton></ButtonCount>)}
  </div>;
  const exportMenu=(
    <GlassDropdownMenu tempo="quick">
      <GlassDropdownMenuTrigger disabled={!report||exporting} className="h-8! px-3.5! text-[13px]! gap-1.5!">
        <Download size={14} aria-hidden="true"/>{exportingLabel()}<ChevronDown size={13} aria-hidden="true"/>
      </GlassDropdownMenuTrigger>
      <GlassDropdownMenuContent align="start" className="min-w-56">
        <GlassDropdownMenuItem onSelect={()=>void exportReport("json")}>
          <Download size={14} aria-hidden="true"/><span><strong>JSON</strong> · {t("完整数据，便于复核")}</span>
        </GlassDropdownMenuItem>
        <GlassDropdownMenuItem onSelect={()=>void exportReport("csv")}>
          <Download size={14} aria-hidden="true"/><span><strong>CSV</strong> · {t("表格数据，便于用 Excel 打开")}</span>
        </GlassDropdownMenuItem>
      </GlassDropdownMenuContent>
    </GlassDropdownMenu>
  );
  const summaryActions=<div className="batch-summary-actions">
    {task&&<span className="batch-task-id" title={task.id}>{t("任务 {0}",[taskLabel(task.id)])}</span>}
    <span className="batch-count" role="status" aria-live="polite">{t("显示 {0} / {1} 个游戏",[filtered.length,rows.length])}</span>
    <GlassButton size="sm" onClick={rescan}>{t("重新扫描")}</GlassButton>
  </div>;
  const table=<div className="batch-table" role="group" aria-label={t("兼容性扫描结果")} tabIndex={0}>
    <table data-driver={showDriver}><thead><tr><th>{t("游戏")}</th><th>{t("状态")}</th><th>API</th><th>{t("原生能力")}</th><th>{t("可用路线")}</th>{showDriver&&<th>{t("驱动补帧")}</th>}</tr></thead>
      <tbody>{filtered.map(({row,index,gameDir})=><tr key={`${row.name}-${index}`}><td><div className="batch-game-cell"><strong>{row.name}</strong>{onOpenGame&&gameDir&&<button type="button" className="batch-jump" onClick={()=>{closed();onOpenGame(gameDir);}}>{t("前往游戏配置")}<ArrowRight size={12} aria-hidden="true"/></button>}</div>{row.exe&&<small className="path">{row.exe}</small>}{(row.candidateCount||0)>1&&<small>{t("在 {0} 个候选程序中评估此程序",[row.candidateCount])}</small>}{row.message&&<small>{t(row.message)}</small>}</td>
        <td><span className="batch-status" data-status={row.status}>{statusLabel(row.status)}</span>{row.antiCheat&&<small>{t("检测到反作弊")}</small>}</td>
        <td>{row.api||"—"}{row.bitness&&<small>{row.bitness}-bit</small>}</td>
        <td>{[[row.nativeDlss,"DLSS"],[row.nativeFg,"FG"],[row.nativeDlssFg,"DLSS FG"]].filter(item=>item[0]).map(item=>item[1]).join(" · ")||(row.exe||row.bitness?t("未检测到"):"—")}</td>
        <td>{row.routes.length?row.routes.map(id=>t(gameRouteLabels[id]||id)).join(" / "):"—"}
          {row.recommendedRoute&&<small>{t("推荐路线 · {0}",[t(gameRouteLabels[row.recommendedRoute]||row.recommendedRoute)])}</small>}</td>
        {showDriver&&<td>{row.driverHint?<>{t("此显卡可在 AMD Software: Adrenalin Edition 中设置 AFMF 驱动补帧。")}
          {row.driverHint==="afmf-fullscreen"&&<small>{t("RX 6000 系列需要独占全屏。")}</small>}</>:"—"}</td>}</tr>)}</tbody></table>
  </div>;
  return <Modal title={t("批量兼容性扫描")} className="batch-modal" onClose={closed} footer={dismiss => <><div className="batch-export">{exportMenu}</div><GlassButton size="sm" onClick={dismiss}>{t("关闭报告")}</GlassButton></>}>
    <div className="batch-scan">
      <p className="muted batch-intro">{t("只读取游戏文件与兼容性信息，不修改游戏；报告不包含绝对路径。")}</p>
      {running&&<div className="batch-progress">
        <span className="batch-progress-copy" role="status" aria-live="polite">{starting&&!task?t("正在启动只读扫描…"):t("正在只读扫描 {0} / {1} 个游戏…",[rows.length,total])}</span>
        {starting&&!task&&<span className="batch-progress-track" aria-hidden="true"><i/></span>}
        {task&&<ProgressBar className="batch-progress-bar" max={Math.max(total,1)} value={rows.length} aria-label={t("批量扫描进度")}/>}
        {task?.currentGame&&<span className="batch-progress-current">{tWithLiterals("正在读取：{0}",[task.currentGame])}</span>}
        {task&&<span className="batch-task-id" title={task.id}>{t("任务 {0}",[taskLabel(task.id)])}</span>}
        {task&&<GlassButton size="sm" className="batch-stop" disabled={stopping} onClick={()=>void stop()}>{stopping?t("正在停止…"):t("停止扫描")}</GlassButton>}
      </div>}
      {(error||task?.status==="error")&&<div role="alert" className="error batch-error"><span>{t(error||task?.message||"扫描失败")}</span><GlassButton size="sm" onClick={rescan}>{t("重试")}</GlassButton></div>}
      {(report||rows.length>0)&&<>
        {report&&<div className="batch-summary">
          <div className="batch-summary-copy">
            {task?.status==="error"?
              <><strong>{t("扫描失败：{0} / {1} 个游戏",[rows.length,total])}</strong><span>{t("已完成的部分报告已保留，可导出。")}</span></>:
              report.complete===false?
              <><strong>{t("扫描已停止：{0} / {1} 个游戏",[rows.length,total])}</strong><span>{t("部分报告已保留，可导出。")}</span></>:
              <><strong>{t("扫描完成：{0} 个游戏",[rows.length])}</strong>
                <span>{t("可配置 {0} · 需要确认 {1} · 未支持或失败 {2}",[counts.supported,counts.verify,counts.unsupported+counts.error])}</span></>}
          </div>
          {summaryActions}
        </div>}
        {rows.length>0&&<div className="batch-toolbar">
          <div className="batch-query">
            <LibrarySearch
              input={searchInput}
              size="md"
              className="batch-search"
              label={t("搜索游戏、程序或路线")}
              placeholder={t("搜索游戏、程序或路线…")}
              value={query}
              change={setQuery}
              onKeyDown={event => {
                if (event.key === "Escape" && filtering) {
                  event.preventDefault();
                  event.stopPropagation();
                  setStatus("all");
                }
              }}
            />
            {statusButtons}
          </div>
        </div>}
        {rows.length===0?(stopped?<Empty><strong>{t("扫描已停止，未读取任何游戏")}</strong><p>{t("可以重新扫描，或先确认游戏库仍然可用。")}</p></Empty>
          :<Empty><strong>{t("没有可扫描的游戏")}</strong><p>{t("先添加游戏，再运行批量扫描。")}</p></Empty>)
          :filtered.length===0?<Empty><strong>{t("没有匹配的游戏")}</strong><p>{t("调整搜索或筛选条件后重试。")}</p>
            <GlassButton size="sm" onClick={()=>{setQuery("");setStatus("all");searchInput.current?.focus();}}>{t("清除搜索和筛选")}</GlassButton></Empty>
          :table}
      </>}
      {!report&&!running&&!(error||task?.status==="error")&&<Empty><strong>{t("没有可扫描的游戏")}</strong><p>{t("先添加游戏，再运行批量扫描。")}</p></Empty>}
    </div>
  </Modal>;
}
