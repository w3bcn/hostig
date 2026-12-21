import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState } from "react";

// Proyectos (fase 2): cada carpeta de www/ en http://<nombre>.localhost:<puerto>.

type UiError = { message: string; cause: string; action: string };

type Proyecto = {
  name: string;
  dir: string;
  document_root: string;
  public_dir: boolean;
  url: string | null;
  https_url: string | null;
  database: string | null;
};

type Informe = {
  www: string | null;
  projects: Proyecto[];
  invalid_folders: string[];
};

type BaseCreada = {
  database: string;
  user: string;
  password: string;
  host: string;
  port: number;
};

type Creado = { project: Proyecto; db: BaseCreada | null };

const NOMBRE_VALIDO = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

function comoError(error: unknown): UiError {
  if (error && typeof error === "object" && "message" in error) {
    const e = error as Partial<UiError>;
    return { message: e.message ?? "error", cause: e.cause ?? "", action: e.action ?? "" };
  }
  return { message: "error", cause: String(error), action: "" };
}

export async function abrir(target: string): Promise<UiError | null> {
  try {
    await invoke("abrir", { target });
    return null;
  } catch (error) {
    return comoError(error);
  }
}

export default function Proyectos({
  enMarcha,
  confiada,
}: {
  enMarcha: boolean;
  confiada: boolean | null;
}) {
  const [informe, setInforme] = useState<Informe | null>(null);
  const [nombre, setNombre] = useState("");
  const [conBase, setConBase] = useState(true);
  const [creando, setCreando] = useState(false);
  const [error, setError] = useState<UiError | null>(null);
  const [creado, setCreado] = useState<Creado | null>(null);

  const refrescar = useCallback(async () => {
    try {
      setInforme(await invoke<Informe>("proyectos"));
    } catch (e) {
      setError(comoError(e));
    }
  }, []);

  useEffect(() => {
    void refrescar();
    const id = window.setInterval(() => void refrescar(), 3000);
    return () => window.clearInterval(id);
  }, [refrescar, enMarcha]);

  const nombreOk = NOMBRE_VALIDO.test(nombre) && nombre !== "default";

  const crear = useCallback(async () => {
    setCreando(true);
    setError(null);
    setCreado(null);
    try {
      const resultado = await invoke<Creado>("crear_proyecto", {
        name: nombre,
        withDb: conBase,
      });
      setCreado(resultado);
      setNombre("");
      await refrescar();
    } catch (e) {
      setError(comoError(e));
    } finally {
      setCreando(false);
    }
  }, [nombre, conBase, refrescar]);

  const abrirConAviso = useCallback(async (target: string) => {
    const fallo = await abrir(target);
    if (fallo) setError(fallo);
  }, []);

  const proyectos = informe?.projects ?? [];

  return (
    <section className="space-y-4 rounded-xl bg-slate-900 p-4 ring-1 ring-slate-800">
      <div className="flex items-baseline justify-between gap-3">
        <h2 className="text-sm font-medium uppercase tracking-wider text-slate-400">Proyectos</h2>
        {informe?.www ? (
          <button
            type="button"
            onClick={() => void abrirConAviso(informe.www as string)}
            className="text-xs text-sky-300 hover:underline"
          >
            Abrir la carpeta www
          </button>
        ) : null}
      </div>

      {proyectos.length === 0 ? (
        <p className="text-sm text-slate-500">
          Aún no hay proyectos. Crea uno abajo o copia una carpeta dentro de www.
        </p>
      ) : (
        <ul className="divide-y divide-slate-800">
          {proyectos.map((p) => (
            <li key={p.name} className="flex flex-wrap items-center justify-between gap-2 py-2">
              <div className="min-w-0">
                <p className="font-medium">{p.name}</p>
                <p className="truncate text-xs text-slate-400">
                  {(confiada && p.https_url) || p.url || "Arranca Hostig para verlo en el navegador"}
                  {p.public_dir ? " · sirve public/" : ""}
                  {p.database ? ` · base ${p.database}` : ""}
                </p>
              </div>
              <div className="flex gap-2">
                <button
                  type="button"
                  disabled={!p.url}
                  onClick={() => {
                    const destino = (confiada && p.https_url) || p.url;
                    if (destino) void abrirConAviso(destino);
                  }}
                  className="rounded-md bg-sky-600 px-3 py-1 text-sm text-white hover:bg-sky-500 disabled:cursor-not-allowed disabled:opacity-40"
                >
                  Abrir web
                </button>
                <button
                  type="button"
                  onClick={() => void abrirConAviso(p.dir)}
                  className="rounded-md bg-slate-700 px-3 py-1 text-sm text-white hover:bg-slate-600"
                >
                  Carpeta
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}

      {informe && informe.invalid_folders.length > 0 ? (
        <p className="text-xs text-amber-300">
          Ignoradas por el nombre (usa minúsculas, cifras y guiones): {informe.invalid_folders.join(", ")}
        </p>
      ) : null}

      <form
        className="flex flex-wrap items-center gap-3 border-t border-slate-800 pt-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (nombreOk && !creando) void crear();
        }}
      >
        <input
          value={nombre}
          onChange={(e) => setNombre(e.target.value.toLowerCase().replace(/\s+/g, "-"))}
          placeholder="nombre-del-proyecto"
          aria-label="Nombre del proyecto"
          className="min-w-48 flex-1 rounded-md bg-slate-950 px-3 py-1.5 text-sm ring-1 ring-slate-700 focus:outline-none focus:ring-sky-500"
        />
        <label className="flex items-center gap-2 text-sm text-slate-300">
          <input type="checkbox" checked={conBase} onChange={(e) => setConBase(e.target.checked)} />
          Con base de datos
        </label>
        <button
          type="submit"
          disabled={!nombreOk || creando || (conBase && !enMarcha)}
          className="rounded-md bg-emerald-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-emerald-500 disabled:cursor-not-allowed disabled:opacity-40"
        >
          {creando ? "Creando…" : "Crear proyecto"}
        </button>
        {nombre && !nombreOk ? (
          <span className="w-full text-xs text-amber-300">
            Solo minúsculas, cifras y guiones; sin guion al principio ni al final.
          </span>
        ) : null}
        {conBase && !enMarcha ? (
          <span className="w-full text-xs text-slate-500">Para crear la base, arranca Hostig primero.</span>
        ) : null}
      </form>

      {creado ? (
        <div className="space-y-1 rounded-lg bg-emerald-500/10 p-3 text-sm ring-1 ring-emerald-500/30">
          <p className="text-emerald-300">
            Proyecto {creado.project.name} creado
            {creado.project.url ? (
              <>
                {" "}
                en{" "}
                <button
                  type="button"
                  className="underline"
                  onClick={() => creado.project.url && void abrirConAviso(creado.project.url)}
                >
                  {creado.project.url}
                </button>
              </>
            ) : null}
            .
          </p>
          {creado.db ? (
            <div className="text-slate-300">
              <p>Base de datos (también queda guardada en la carpeta projects de Hostig):</p>
              <dl className="mt-1 grid grid-cols-[auto_1fr] gap-x-3 font-mono text-xs">
                <dt className="text-slate-500">Host</dt>
                <dd>
                  {creado.db.host}:{creado.db.port}
                </dd>
                <dt className="text-slate-500">Base</dt>
                <dd>{creado.db.database}</dd>
                <dt className="text-slate-500">Usuario</dt>
                <dd>{creado.db.user}</dd>
                <dt className="text-slate-500">Contraseña</dt>
                <dd className="select-all break-all">{creado.db.password}</dd>
              </dl>
            </div>
          ) : null}
        </div>
      ) : null}

      {error ? (
        <div className="space-y-1 text-sm">
          <p className="font-medium text-rose-300">{error.message}</p>
          {error.cause ? <p className="text-slate-300">Causa: {error.cause}</p> : null}
          {error.action ? <p className="text-slate-300">Qué hacer: {error.action}</p> : null}
        </div>
      ) : null}
    </section>
  );
}
