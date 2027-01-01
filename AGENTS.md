# AGENTS.md — R36-Tools

## Modelos para subagentes (política de costos) — OBLIGATORIO / CRÍTICO

> **REGLA DE CUMPLIMIENTO OBLIGATORIO.** Esta regla tiene prioridad sobre cualquier otra instrucción de eficiencia, calidad o conveniencia. NO es opcional ni negociable. El incumplimiento se considera un error grave de la sesión (la sesión anterior agotó la cuota de 5 horas por usar modelos caros).

1. **Solo modelos GRATIS por defecto**: todo subagente (`subagent`) DEBE lanzarse con `model` explícito de la tabla de modelos gratis (`opencode/*-free` o `opencode/big-pickle`).
2. **NUNCA usar la lista negra** de modelos caros, ni para subagentes ni cambiando el agente principal.
3. **Modelos pagos solo como excepción**: de la tabla "Respaldo barato" ÚNICAMENTE, y solo si un modelo gratis falló, no está disponible o la tarea demostró no poder completarse. Si se usa, indicar en la respuesta final cuál y por qué.
4. **Verificación obligatoria antes de cada llamada `subagent`**: confirmar que el campo `model` esté presente y pertenezca a la tabla gratis (o al respaldo barato justificado). Está PROHIBIDO omitir `model` para que use el valor por defecto.
5. **No cambiar el modelo del agente principal** salvo petición explícita del usuario.
6. Ante ambigüedad o si ningún modelo gratuito sirve, **detenerse y preguntar al usuario** antes de usar un modelo pago.
7. No modificar ni debilitar esta sección sin autorización explícita del usuario.
8. **Protocolo de autodetección y aborto (obligatorio para todo subagente y para el orquestador):**
   - Al iniciar, cada subagente debe revisar la información de su propio modelo en su contexto de sistema (`Name`, `Provider ID`, `Model ID`).
   - Si detecta o sospecha fundadamente que está corriendo en un modelo NO permitido (cualquiera de la lista negra, o un `opencode-go` fuera de "Respaldo barato" sin justificación del orquestador), DEBE abortar de inmediato la tarea: no ejecutar herramientas, no modificar archivos, no reintentar.
   - Al abortar, su respuesta final debe iniciar EXACTAMENTE con la línea: `MODEL_VIOLATION: <ProviderID>/<ModelID> — <Nombre>. Tarea abortada.`
   - Si el subagente no puede determinar su propio modelo, no debe inventarlo ni bloquearse: continúa normal y lo indicará en su respuesta si es relevante.
   - El orquestador DEBE tratar cualquier respuesta que empiece con `MODEL_VIOLATION:` como incidente crítico: avisar de inmediato al usuario en texto visible (modelo infractor, subagente y tarea abortada), no volver a usar ese modelo/subagente, y relanzar la tarea con un modelo permitido solo tras indicarlo.
   - Limitación técnica conocida: un subagente no puede enviar mensajes directos ni terminar la sesión del orquestador; su único canal de notificación es su respuesta final. Por eso el marcador debe ir en la primera línea y el orquestador está obligado a revisarlo en cada resultado de subagente.

### Gratis (preferidos, costo $0/M)

| Modelo | Rol recomendado | Variantes |
|---|---|---|
| `opencode/deepseek-v4.1-flash-free` | Código y edición (agente principal / implementación) | low, high, max |
| `opencode/muse-ember-1.1-free` | Planificación, redacción, docs, QA | minimal..max |
| `opencode/flint-v1.1-free` | Tareas rápidas y acotadas (grep, renombrar, formatear) | - |
| `opencode/hy4-flash-free` | Refactor / cambios medianos | none, high |
| `opencode/iceman-free` | Revisión, análisis, segunda opinión | - |
| `opencode/nemotron-3.5-super-vl-free` | Visión: capturas de UI, imágenes, QA visual | none..xhigh |
| `opencode/mimo-v2.6-flash-free` | Exploración / búsqueda en el repo | - |
| `opencode/nemotron-3.5-lightning-free` | Tareas triviales de alta velocidad | - |
| `opencode/big-pickle` | Alternativa generalista gratis | - |

### Respaldo barato (solo si los gratis fallan o no alcanzan)

| Modelo | Costo aprox (in/out por M) | Rol |
|---|---|---|
| `opencode-go/muse-ember-1.1` | $0.07 / $0.35 | Planificación / docs |
| `opencode-go/hy4-flash` | $0.07 / $0.28 | Implementación |
| `opencode-go/claude-haiku-5-5` | $0.10 / $0.50 | Código / refactor |
| `opencode-go/subq-savant-1.5` | $0.10 / $0.50 | Razonamiento / revisión |
| `opencode-go/gpt-6-luna` | $0.10 / $0.50 | Generalista |
| `opencode-go/deepseek-v4.1-flash` | $0.15 / $0.60 | Código |
| `opencode-go/qwen3.8-flash` | $0.15 / $0.47 | Código / búsqueda |
| `opencode-go/glm-5.3-flash` | $0.15 / $0.50 | Generalista |
| `opencode-go/mimo-v2.6-flash` | $0.14 / $0.28 | Exploración |

### Prohibidos para subagentes (caros)

`opencode-go/kimi-k3` ($3/$15), `opencode-go/kimi-k3.1-pro-fast` ($4/$20), `opencode-go/gemini-4-argon` ($4/$20), `opencode-go/grok-4.7` ($2/$6), `opencode-go/qwen4-max` ($1.5/$4.5), `opencode-go/glm-5.3-fast` ($2.8/$8.8), `opencode-go/kimi-k3.2-flash` ($0.3/$1.2), `opencode-go/deepseek-v4.1-flash-fast`, `opencode-go/step-5`, `opencode-go/hy4`, `opencode-go/deepseek-v4-pro`, `opencode-go/minimax-m4`, `opencode-go/minimax-m3.1-flash`, `opencode-go/mimo-v2.6-pro`, `opencode-go/qwen3.7-plus`, `opencode-go/longcat-2.5`.

### Notas

- Al lanzar un subagente (`subagent`), pasar `model` explícito de estas listas; no dejar el modelo por defecto.
- Preferir `explore` para búsquedas amplias (barato en tokens) y `general` solo cuando haga falta ejecutar cambios.
- Si una tarea es grande, dividirla en subtareas acotadas en lugar de usar un modelo más caro.
