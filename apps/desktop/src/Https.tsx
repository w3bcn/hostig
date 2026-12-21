import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useState } from "react";

// HTTPS local (fase 2): estado de la CA de Hostig y confiar en ella.

type UiError = { message: string; cause: string; action: string };

type Estado = {
  ca: string;
  sha1: string;
  sha256: string;
  trusted: boolean | null;
  https_port: number | null;
};

type Resultado = { ok: boolean; detail: Record<string, unknown> };

function comoError(error: unknown): UiError {
  if (error && typeof error === "object" && "message" in error) {
    const e = error as Partial<UiError>;
    return { message: e.message ?? "error", cause: e.cause ?? "", action: e.action ?? "" };
  }
  return { message: "error", cause: String(error), action: "" };
}

function texto(valor: unknown): string | null {
  return typeof valor === "string" && valor ? valor : null;
}

export default function Https({
  enMarcha,
  onCambio,
}: {
  enMarcha: boolean;
  onCambio: (confiada: boolean | null) => void;
}) {
  const [estado, setEstado] = useState<Estado | null>(null);
  const [ocupado, setOcupado] = useState(false);
  const [error, setError] = useState<UiError | null>(null);
  const [nota, setNota] = useState<string | null>(null);

  const refrescar = useCallback(async () => {
    try {
      const nuevo = await invoke<Estado>("https_estado");
      setEstado(nuevo);
      onCambio(nuevo.trusted);
    } catch (e) {
      setError(comoError(e));
    }
  }, [onCambio]);

  useEffect(() => {
    if (enMarcha) void refrescar();
  }, [enMarcha, refrescar]);

  const ejecutar = useCallback(
    async (comando: "confiar_ca" | "quitar_ca") => {
      setOcupado(true);
      setError(null);
      setNota(null);
      try {
        const r = await invoke<Resultado>(comando);
        if (!r.ok) {
          setError({
            message: texto(r.detail.message) ?? "no se completó",
            cause: texto(r.detail.cause) ?? JSON.stringify(r.detail),
            action: texto(r.detail.action) ?? "",
          });
        } else {
          setNota(
            comando === "confiar_ca"
              ? "Listo. Cierra y vuelve a abrir el navegador para que reconozca el certificado."
              : "La CA de Hostig ya no está entre las de confianza de tu usuario.",
          );
        }
        const sistema = texto(r.detail.system);
        if (sistema) setNota((n) => (n ? `${n} ` : "") + `Opcional, ${sistema}.`);
      } catch (e) {
        setError(comoError(e));
      } finally {
        setOcupado(false);
        void refrescar();
      }
    },
    [refrescar],
  );

  if (!enMarcha && !estado) return null;

  return (
    <section className="space-y-3 rounded-xl bg-slate-900 p-4 ring-1 ring-slate-800">
      <div className="flex items-baseline justify-between gap-3">
        <h2 className="text-sm font-medium uppercase tracking-wider text-slate-400">HTTPS local</h2>
        <span className="text-xs text-slate-400">
          {estado?.https_port ? `Puerto ${estado.https_port}` : "HTTPS apagado"}
        </span>
      </div>

      {estado ? (
        <>
          <p className="text-sm text-slate-300">
            {estado.trusted === true
              ? "Tu navegador confía en la CA de Hostig: los proyectos abren con candado y sin avisos."
              : estado.trusted === false
                ? "Los proyectos ya responden por https, pero el navegador avisará hasta que confíes en la CA de Hostig."
                : "No se pudo comprobar si tu navegador confía en la CA de Hostig."}
          </p>
          <p className="text-xs text-slate-500">
            La CA es solo tuya: se creó en este equipo y solo puede firmar nombres <code>*.localhost</code>,
            <code> 127.0.0.1</code> y <code>::1</code>, así que no sirve para ningún sitio de internet.
            Confiar en ella no pide administrador; Windows te pedirá confirmarlo.
          </p>
          <div className="flex flex-wrap gap-2">
            {estado.trusted !== true ? (
              <button
                type="button"
                disabled={ocupado}
                onClick={() => void ejecutar("confiar_ca")}
                className="rounded-md bg-emerald-600 px-4 py-1.5 text-sm font-medium text-white hover:bg-emerald-500 disabled:cursor-not-allowed disabled:opacity-40"
              >
                {ocupado ? "Esperando…" : "Confiar en la CA de Hostig"}
              </button>
            ) : (
              <button
                type="button"
                disabled={ocupado}
                onClick={() => void ejecutar("quitar_ca")}
                className="rounded-md bg-slate-700 px-4 py-1.5 text-sm text-white hover:bg-slate-600 disabled:cursor-not-allowed disabled:opacity-40"
              >
                Dejar de confiar
              </button>
            )}
          </div>
          <details className="text-xs text-slate-500">
            <summary className="cursor-pointer">Huella de la CA</summary>
            <p className="mt-1 break-all font-mono">SHA-256 {estado.sha256}</p>
            <p className="break-all font-mono">SHA-1 {estado.sha1}</p>
            <p className="break-all">{estado.ca}</p>
          </details>
        </>
      ) : (
        <p className="text-sm text-slate-500">Consultando…</p>
      )}

      {nota ? <p className="text-sm text-emerald-300">{nota}</p> : null}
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
