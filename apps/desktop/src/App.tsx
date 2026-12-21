import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import Https from "./Https";
import Proyectos, { abrir } from "./Proyectos";

// Ventana: estado, arrancar, parar, proyectos (fase 2) y última causa.
// No gestiona procesos: todo pasa por el supervisor (los comandos de src-tauri).

type UiError = { message: string; cause: string; action: string };

type ServiceStatus = {
  state?: string;
  port?: number;
  pid?: number | null;
  version?: string;
  error?: string | null;
  workers?: unknown[];
};

type Estado = {
  supervisor: { running: boolean; pid?: number };
  stack: { mariadb: ServiceStatus; php: ServiceStatus; apache: ServiceStatus } | null;
};

type Job = {
  job_id: string;
  state: string;
  error?: UiError | null;
};

type Accion = "arrancar" | "parar";

const SERVICIOS: { key: "apache" | "php" | "mariadb"; nombre: string }[] = [
  { key: "apache", nombre: "Apache" },
  { key: "php", nombre: "PHP" },
  { key: "mariadb", nombre: "MariaDB" },
];

const ETIQUETA: Record<string, string> = {
  running: "En marcha",
  starting: "Arrancando",
  stopping: "Parando",
  stopped: "Parado",
  failed: "Con fallo",
  hung: "Colgado",
};

function tono(state?: string): string {
  switch (state) {
    case "running":
      return "bg-emerald-500/15 text-emerald-300 ring-emerald-500/40";
    case "starting":
    case "stopping":
      return "bg-amber-500/15 text-amber-300 ring-amber-500/40";
    case "failed":
    case "hung":
      return "bg-rose-500/15 text-rose-300 ring-rose-500/40";
    default:
      return "bg-slate-500/15 text-slate-300 ring-slate-500/40";
  }
}

function comoError(error: unknown): UiError {
  if (error && typeof error === "object" && "message" in error) {
    const e = error as Partial<UiError>;
    return {
      message: e.message ?? "error",
      cause: e.cause ?? "",
      action: e.action ?? "",
    };
  }
  return { message: "error", cause: String(error), action: "" };
}

export default function App() {
  const [estado, setEstado] = useState<Estado | null>(null);
  const [accion, setAccion] = useState<Accion | null>(null);
  const [causa, setCausa] = useState<UiError | null>(null);
  const [aviso, setAviso] = useState<string | null>(null);
  const [confiada, setConfiada] = useState<boolean | null>(null);
  const vivo = useRef(true);

  const refrescar = useCallback(async () => {
    try {
      const nuevo = await invoke<Estado>("estado");
      if (vivo.current) setEstado(nuevo);
    } catch (error) {
      if (vivo.current) setCausa(comoError(error));
    }
  }, []);

  useEffect(() => {
    vivo.current = true;
    void refrescar();
    const id = window.setInterval(() => void refrescar(), 2000);
    return () => {
      vivo.current = false;
      window.clearInterval(id);
    };
  }, [refrescar]);

  const ejecutar = useCallback(
    async (que: Accion) => {
      setAccion(que);
      setAviso(null);
      try {
        let job = await invoke<Job>(que);
        while (job.state !== "succeeded" && job.state !== "failed") {
          await new Promise((r) => window.setTimeout(r, 500));
          job = await invoke<Job>("trabajo", { jobId: job.job_id });
          void refrescar();
        }
        if (job.state === "failed") {
          setCausa(job.error ?? { message: "falló", cause: "sin detalle", action: "" });
        } else {
          setCausa(null);
          setAviso(que === "arrancar" ? "Stack en marcha." : "Stack parado.");
        }
      } catch (error) {
        setCausa(comoError(error));
      } finally {
        setAccion(null);
        void refrescar();
      }
    },
    [refrescar],
  );

  const stack = estado?.stack ?? null;
  const algoEnMarcha =
    stack !== null && SERVICIOS.some(({ key }) => stack[key]?.state && stack[key]?.state !== "stopped");
  const todoEnMarcha =
    stack !== null && SERVICIOS.every(({ key }) => stack[key]?.state === "running");
  const errores = stack
    ? SERVICIOS.filter(({ key }) => stack[key]?.error).map(({ key, nombre }) => ({
        nombre,
        texto: stack[key]?.error as string,
      }))
    : [];

  return (
    <main className="min-h-screen bg-slate-950 p-8 text-slate-100">
      <div className="mx-auto max-w-3xl space-y-6">
        <header className="flex items-baseline justify-between">
          <div>
            <p className="text-sm uppercase tracking-[0.2em] text-slate-400">Hostig</p>
            <h1 className="text-3xl font-semibold tracking-tight">Servidor local</h1>
          </div>
          <p className="text-sm text-slate-400">
            {estado === null
              ? "Consultando…"
              : estado.supervisor.running
                ? `Supervisor en marcha (PID ${estado.supervisor.pid})`
                : "Supervisor parado"}
          </p>
        </header>

        <section className="grid gap-3 sm:grid-cols-3">
          {SERVICIOS.map(({ key, nombre }) => {
            const s = stack?.[key];
            const state = s?.state ?? "stopped";
            return (
              <article key={key} className="rounded-xl bg-slate-900 p-4 ring-1 ring-slate-800">
                <div className="flex items-center justify-between">
                  <h2 className="font-medium">{nombre}</h2>
                  <span className={`rounded-full px-2 py-0.5 text-xs ring-1 ${tono(state)}`}>
                    {ETIQUETA[state] ?? state}
                  </span>
                </div>
                <dl className="mt-3 space-y-1 text-sm text-slate-400">
                  {s?.version ? (
                    <div className="flex justify-between">
                      <dt>Versión</dt>
                      <dd className="text-slate-200">{s.version}</dd>
                    </div>
                  ) : null}
                  {s?.port ? (
                    <div className="flex justify-between">
                      <dt>Puerto</dt>
                      <dd className="text-slate-200">{s.port}</dd>
                    </div>
                  ) : null}
                  {s?.pid ? (
                    <div className="flex justify-between">
                      <dt>PID</dt>
                      <dd className="text-slate-200">{s.pid}</dd>
                    </div>
                  ) : null}
                  {key === "php" && Array.isArray(s?.workers) && s.workers.length > 0 ? (
                    <div className="flex justify-between">
                      <dt>Procesos</dt>
                      <dd className="text-slate-200">{s.workers.length}</dd>
                    </div>
                  ) : null}
                </dl>
              </article>
            );
          })}
        </section>

        <section className="flex flex-wrap items-center gap-3">
          <button
            type="button"
            onClick={() => void ejecutar("arrancar")}
            disabled={accion !== null || todoEnMarcha}
            className="rounded-lg bg-emerald-600 px-5 py-2 font-medium text-white hover:bg-emerald-500 disabled:cursor-not-allowed disabled:opacity-40"
          >
            {accion === "arrancar" ? "Arrancando…" : "Arrancar"}
          </button>
          <button
            type="button"
            onClick={() => void ejecutar("parar")}
            disabled={accion !== null || !algoEnMarcha}
            className="rounded-lg bg-slate-700 px-5 py-2 font-medium text-white hover:bg-slate-600 disabled:cursor-not-allowed disabled:opacity-40"
          >
            {accion === "parar" ? "Parando (con copia si toca)…" : "Parar"}
          </button>
          {todoEnMarcha && stack?.apache.port ? (
            <span className="text-sm text-slate-400">
              Web en{" "}
              <button
                type="button"
                className="text-sky-300 hover:underline"
                onClick={() => void abrir(`http://127.0.0.1:${stack.apache.port}/`)}
              >
                http://127.0.0.1:{stack.apache.port}/
              </button>
            </span>
          ) : null}
          {aviso ? <span className="text-sm text-emerald-300">{aviso}</span> : null}
        </section>

        <Proyectos enMarcha={todoEnMarcha} confiada={confiada} />

        <Https enMarcha={todoEnMarcha} onCambio={setConfiada} />

        <section className="rounded-xl bg-slate-900 p-4 ring-1 ring-slate-800">
          <h2 className="text-sm font-medium uppercase tracking-wider text-slate-400">Última causa</h2>
          {causa === null && errores.length === 0 ? (
            <p className="mt-2 text-sm text-slate-500">Sin fallos.</p>
          ) : null}
          {causa ? (
            <div className="mt-2 space-y-1 text-sm">
              <p className="font-medium text-rose-300">{causa.message}</p>
              {causa.cause ? <p className="text-slate-300">Causa: {causa.cause}</p> : null}
              {causa.action ? <p className="text-slate-300">Qué hacer: {causa.action}</p> : null}
            </div>
          ) : null}
          {errores.map((e) => (
            <p key={e.nombre} className="mt-2 text-sm text-slate-300">
              <span className="text-rose-300">{e.nombre}:</span> {e.texto}
            </p>
          ))}
        </section>

        <p className="text-xs text-slate-500">
          Cerrar esta ventana no para los servidores. Para pararlos, usa Parar o <code>hostig stop</code>.
        </p>
      </div>
    </main>
  );
}
