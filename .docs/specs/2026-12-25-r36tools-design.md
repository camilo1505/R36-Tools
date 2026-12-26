# R36Tools — Especificación de requisitos y diseño

- **Fecha:** 2026-12-25
- **Estado:** Aprobado para planificación
- **Aplicación:** R36Tools
- **Stack:** Rust + Tauri 2, frontend TypeScript (Vite)
- **Plataforma anfitriona:** Linux de escritorio

## 1. Visión

R36Tools es una aplicación de escritorio para Linux que permite gestionar desde un PC las
tarjetas SD de consolas portátiles de la familia R36 (R36S, R36H, R36 Max y clones
compatibles con RK3326): inspeccionar y organizar bibliotecas de ROMs, BIOS, emuladores y
metadatos, y —en una segunda fase— detectar, respaldar, restaurar, crear y flashear las
propias SD y sus sistemas operativos.

La aplicación no ejecuta juegos ni emula consolas. Su valor es ofrecer una alternativa
segura, reproducible y comprensible a editar carpetas y dispositivos manualmente.

## 2. Objetivos y criterios de éxito

- Gestionar bibliotecas de ROMs sin pérdida de datos y con operaciones reversibles cuando
  sea posible.
- Detectar de forma fiable el sistema operativo y la estructura de cada SD soportada.
- Automatizar tareas repetitivas (renombrado por DAT, agrupación multi-disco, metadatos)
  manteniendo siempre una vista previa antes de modificar archivos.
- Aislar toda operación privilegiada en un helper mínimo que nunca acepte comandos
  arbitrarios.
- Distribuir la aplicación en RPM, DEB y AppImage para Linux.

## 3. Alcance

### 3.1 Plataforma y dispositivos

- **Anfitrión:** solo Linux de escritorio.
- **Consolas objetivo:** familia R36 con RK3326 (R36S, R36H, R36 Max y clones compatibles).
- **Sistemas operativos soportados:** ArkOS, EmuELEC, muOS, Batocera y Knulli.
- **Formatos de imagen de SO para fase 2:** `.img`, `.img.gz` y `.img.xz` locales.

### 3.2 Fase 1 — Biblioteca de ROMs (MVP)

Incluye detección de la SD y del SO, inventario de ROMs/BIOS/emuladores, adición,
eliminación con papelera, renombrado por DAT, agrupación multi-disco en `.m3u`,
conversión opcional a `.chd`, metadatos con ScreenScraper y escritura de `gamelist.xml`.

### 3.3 Fase 2 — Gestión de SD y sistemas operativos

Incluye información del dispositivo y de sus particiones, detección del SO instalado,
backup/restauración completa por imagen, copia ligera de datos, creación/flasheo de SD
desde una imagen local, verificación posterior y restauración a fábrica.

### 3.4 Fuera de alcance

- Windows y macOS.
- Ejecución de juegos o emulación.
- Descarga automática de imágenes de sistemas operativos.
- Sincronización en la nube.
- Consolas de otras familias o arquitecturas.
- Redimensionado automático de particiones tras el flasheo o edición manual de la tabla de
  particiones, salvo el borrado completo necesario para restaurar a fábrica o flashear
  una imagen local.
- Firma, compilación o desarrollo de sistemas operativos personalizados.

## 4. Decisiones de arquitectura

Se adopta un **núcleo Rust modular con helper privilegiado mínimo**, descartando lógica de
negocio en TypeScript o un motor CLI separado.

### 4.1 Estructura del workspace

- **`crates/r36-core`** — dominio sin dependencias de Tauri: modelos, perfiles de SO,
  escaneo, parsers de DAT y `gamelist.xml`, cliente ScreenScraper con caché, planificador
  y ejecutor de operaciones, papelera, historial, adaptador de `chdman` y abstracciones
  del sistema (sistema de archivos, procesos, reloj, transporte HTTP) sustituibles en
  pruebas.
- **`crates/r36-ipc`** — contrato tipado entre la aplicación y el helper: peticiones,
  respuestas, errores, progreso y testigos de confirmación.
- **`src-tauri/`** — capa fina Tauri 2: comandos que delegan en el núcleo, eventos de
  progreso hacia la UI y gestión de la ventana. No contiene reglas de negocio.
- **`src-helper/`** — binario `r36tools-helper`, ejecutado como root únicamente a través
  de `pkexec`/polkit.
- **`src/`** — frontend TypeScript: vistas, estado de interfaz y llamadas a los comandos
  Tauri.

### 4.2 Perfiles de SO declarativos

Cada SO (ArkOS, EmuELEC, muOS, Batocera, Knulli) se define como datos versionados, no
como código disperso. Un perfil describe:

- Marcadores de detección y reglas de confianza.
- Carpetas de ROMs por sistema, identificadores de sistema y extensiones admitidas.
- Rutas de configuración de EmulationStation y de emuladores.
- BIOS requeridas por sistema (nombres y ubicaciones esperadas).
- Ruta y esquema de `gamelist.xml`, carpetas de imágenes/vídeos y convenciones de medios.
- Reglas multi-disco por sistema (extensiones de disco, formato `.m3u`, elegibilidad CHD).

Añadir o corregir un perfil no debe requerir cambios en la lógica del núcleo.

### 4.3 Helper privilegiado y modelo de seguridad

La interfaz nunca se ejecuta como root ni invoca una shell privilegiada.

- El helper acepta únicamente operaciones tipadas:
  - Listar dispositivos de bloque y particiones.
  - Montar y desmontar una partición concreta bajo un punto de montaje controlado por la
    aplicación (`/run/r36tools/<id>`).
  - Operaciones de archivos confinadas a la raíz de ese montaje (leer, crear, renombrar,
    mover, eliminar, escribir) necesarias para las acciones planificadas.
  - En fase 2: leer/escribir imágenes sobre un dispositivo validado.
- Cada petición revalida la identidad del dispositivo (ruta, tamaño, particiones y
  atributos disponibles en sysfs) contra el estado con el que se planificó la operación.
- El helper rechaza siempre discos que contengan el sistema anfitrión o que no hayan sido
  seleccionados explícitamente por el usuario.
- Las escrituras destructivas requieren un testigo de confirmación emitido tras la vista
  previa del plan y con caducidad.
- Las rutas se validan y normalizan; se rechazan traversal, enlaces fuera del montaje y
  argumentos no reconocidos.
- Los errores se devuelven de forma estructurada y nunca se interpretan como comandos.
- Se incluye política polkit y pruebas de confinamiento.

### 4.4 Almacenamiento local

- **Configuración:** `~/.config/r36tools/` (preferencias, perfiles elegidos, rutas de DAT
  y de `chdman`).
- **Datos:** SQLite con migraciones en `~/.local/share/r36tools/r36tools.db` para caché
  de metadatos, dispositivos conocidos, índice de bibliotecas e historial de operaciones.
- **Caché de medios:** `~/.cache/r36tools/`.
- **Credenciales de ScreenScraper:** en el llavero del sistema (Secret Service). Si el
  llavero no está disponible, se solicitan por sesión y no se persisten en disco.
- **Papelera:** `.r36tools/trash/` en la misma SD, con metadatos de ruta original junto a
  cada elemento para permitir restauración incluso desde otro equipo.

### 4.5 Consistencia y concurrencia

- Toda operación que modifica la SD se planifica antes de ejecutarse. El plan indica
  cambios, colisiones, espacio requerido y elementos afectados.
- Las operaciones se ejecutan de forma atómica siempre que el sistema de archivos lo
  permita: copia a temporal + renombrado, conversión CHD a temporal + sustitución
  confirmada. Los borrados se implementan como renombrado atómico a la papelera.
- Las operaciones de escritura se serializan por dispositivo. Los escaneos de solo lectura
  pueden progresar por sistema sin bloquear la interfaz.
- El historial registra la información necesaria para deshacer; si los archivos o el
  dispositivo cambiaron desde entonces, la app rechaza el deshacer con una explicación.
- Cancelar una operación deja la SD en un estado consistente y elimina temporales
  incompletos.

## 5. Requisitos funcionales — Fase 1

### 5.1 Detección y escaneo

- **RF-01 Selección de SD:** el usuario puede elegir un volumen/partición montado o un
  dispositivo extraíble detectado. La app muestra modelo, capacidad, particiones y puntos
  de montaje antes de continuar.
- **RF-02 Detección de SO:** la app identifica el perfil de SO más probable mediante
  marcadores estructurales y etiquetas, muestra el nivel de confianza y permite
  seleccionar o corregir el perfil manualmente. Un perfil dudoso exige confirmación antes
  de cualquier escritura.
- **RF-03 Inventario:** por cada sistema del perfil se listan ROMs, formatos y tamaños.
  Los formatos multiarchivo (`cue+bin`, `gdi`, etc.) se tratan como una sola unidad.
  Las ROMs incompletas o sin sistema se marcan como advertencia.
- **RF-04 BIOS:** se informa por sistema qué BIOS requeridas están presentes, faltantes o
  no verificables. No se descargan BIOS.
- **RF-05 Emuladores:** se lee la configuración del SO para listar los emuladores
  configurados por sistema, sus sistemas cubiertos y advertencias cuando falta
  configuración o BIOS para las ROMs detectadas.
- **RF-06 Rendimiento y progreso:** el escaneo no bloquea la interfaz, informa progreso y
  permite cancelarse. El cálculo de hashes se ejecuta en segundo plano y no es obligatorio
  para mostrar el inventario básico.

### 5.2 Operaciones sobre ROMs

- **RF-07 Añadir ROMs:** selector de archivos o arrastrar y soltar; clasificación por
  sistema según extensión y perfil; detección de duplicados por hash y nombre; vista
  previa con conflictos y espacio requerido; cola con progreso y cancelación.
- **RF-08 Resolución de conflictos:** ante nombres coincidentes, el usuario elige de forma
  explícita omitir, renombrar o sustituir. Nunca se sobrescribe por defecto.
- **RF-09 Eliminar:** mueve el elemento completo (incluidos todos los archivos de una ROM
  multiarchivo) a `.r36tools/trash`; nunca borra parcialmente. La purga de la papelera es
  una acción explícita.
- **RF-10 Restaurar desde papelera:** devuelve los elementos a su ruta original si está
  disponible; informa conflictos si la ruta está ocupada.
- **RF-11 Renombrar por DAT:** acepta DAT de No-Intro/Redump aportados por el usuario;
  identifica ROMs por hash (priorizando coincidencia exacta) y nombre como respaldo;
  presenta vista previa con cambios, no coincidentes y colisiones; ejecuta renombrados
  atómicos y permite deshacer.
- **RF-12 Agrupar multi-disco:** detecta conjuntos multi-disco y genera o actualiza el
  `.m3u` correspondiente con rutas relativas correctas. No modifica las imágenes de disco.
- **RF-13 Convertir a CHD:** opcional y disponible solo si `chdman` está configurado;
  convierte a un archivo temporal, lo valida y solo entonces sustituye según el plan. Los
  originales se conservan o mueven a papelera únicamente tras confirmación explícita.
- **RF-14 Metadatos ScreenScraper:** permite configurar credenciales; consulta con límite
  de peticiones, caché local y reintentos; permite revisar coincidencias dudosas; escribe
  o actualiza `gamelist.xml` conservando campos y valores existentes del usuario; descarga
  imágenes/vídeos a las rutas del perfil.
- **RF-15 Historial y deshacer:** registra operaciones con fecha, dispositivo, plan y
  resultado; permite deshacer las operaciones marcadas como reversibles y rechaza las que
  ya no son aplicables.

### 5.3 Experiencia de uso

- **RF-16 Vistas:** inicio/resumen de SD, biblioteca por sistema con filtros y búsqueda,
  panel de detalle de ROM, cola de operaciones con progreso y vista de historial/papelera,
  y ajustes (credenciales, DAT, ruta de `chdman`, purga de caché).
- **RF-17 Idioma:** la interfaz se presenta en español.
- **RF-18 Confirmaciones:** toda acción destructiva o masiva muestra su plan y requiere
  confirmación; las acciones irreversibles de fase 2 requieren confirmación reforzada.

## 6. Requisitos funcionales — Fase 2

- **RF-20 Información de dispositivo:** modelo, capacidad, tabla de particiones, sistemas
  de archivos, estado de montaje y uso de espacio.
- **RF-21 Detección de SO instalado:** identifica el SO y su versión cuando sea detectable
  a partir de las particiones y archivos del sistema, coherente con los perfiles de fase 1.
- **RF-22 Backup completo:** crea una imagen comprimida verificable de la SD completa,
  con cálculo de checksum y progreso; permite restaurarla sobre un dispositivo de
  capacidad suficiente con verificación de checksum.
- **RF-23 Copia ligera de datos:** copia y restaura de forma independiente ROMs, partidas
  guardadas, BIOS y configuración.
- **RF-24 Crear/flashear SD desde imagen local:** selección de `.img`, `.img.gz` o
  `.img.xz`, validación de integridad y checksum cuando se aporte, plan de escritura con
  tamaño y dispositivo destino, flasheo con progreso/cancelación y verificación posterior
  por lectura.
- **RF-25 Restaurar a fábrica:** ofrece dos variantes explícitas: borrar todas las
  particiones de la SD dejándola lista para una instalación limpia, o flashear directamente
  una imagen local. Ambas exigen confirmación reforzada y nunca se aplican a discos del
  sistema.
- **RF-26 Protección de dispositivos:** el helper rechaza escribir si el dispositivo cambia
  de identidad durante la operación, si no hay espacio, si la imagen no es válida o si el
  destino es un disco del sistema.

## 7. Modelo de datos

- **Dispositivo SD:** identificador, ruta, modelo, capacidad, particiones, sistemas de
  archivos, puntos de montaje, huella de identidad y estado.
- **Perfil de SO detectado:** identificador de SO, versión opcional, confianza y origen
  (automático o manual).
- **Sistema:** identificador, carpeta de ROMs, extensiones admitidas, emuladores
  configurados y BIOS requeridas.
- **ROM:** identificador, sistema, archivos que la componen, formato, tamaño, hashes y
  resultado de coincidencia DAT.
- **Metadato:** campos de juego, medios asociados, origen de cada campo (usuario o
  proveedor) y estado de sincronización con `gamelist.xml`.
- **Operación:** identificador, tipo, dispositivo, plan, estado, progreso, resultado,
  fecha y datos de deshacer.
- **Entrada de papelera:** ruta original, ruta de papelera, operación asociada y fecha.

## 8. Manejo de errores y casos límite

- SD desconectada o desmontada durante una operación: abortar de forma segura, registrar
  el estado parcial, limpiar temporales y no marcar la operación como completada.
- Colisiones de nombres: resueltas explícitamente en el plan antes de escribir.
- ROM multiarchivo incompleta o corrupta: marcada y bloqueada para operaciones parciales.
- Perfil de SO no reconocido o ambiguo: modo de solo lectura hasta confirmación manual.
- Sin red, error de ScreenScraper o límite alcanzado: reintentos con espera exponencial;
  las operaciones locales no dependen de la red y la caché sigue disponible.
- `chdman` ausente o fallo de conversión: la operación se deshabilita en el plan o se
  revierte eliminando solo los temporales; los originales permanecen intactos.
- Espacio insuficiente: detectado en la planificación antes de modificar archivos.
- Deshacer no aplicable por cambios posteriores: rechazado con explicación.
- Selección de disco del sistema: rechazada siempre por el helper, aunque la UI falle.
- Credenciales inválidas o ausentes: la app sigue operando en modo local y solicita
  credenciales solo al usar ScreenScraper.

## 9. Estrategia de pruebas

- **Unitarias:** perfiles de SO, parsers de `gamelist.xml` y DAT, cálculo de hashes,
  detección de formatos multiarchivo, generación de `.m3u`, planificador y reglas de
  conflictos, cliente ScreenScraper con transporte simulado.
- **Integración con fixtures:** árboles de SD simulados para ArkOS, EmuELEC, muOS,
  Batocera y Knulli; verificación de escaneo de solo lectura, planes, ejecución atómica,
  papelera, restauración, historial y deshacer.
- **Seguridad del helper:** pruebas de confinamiento de rutas, rechazo de traversal,
  dispositivos no autorizados, discos del sistema, testigos inválidos o caducados y
  peticiones malformadas.
- **Imágenes y dispositivos:** pruebas con dispositivos de bucle y archivos de imagen
  simulados para backup, restauración, flasheo y verificación; pruebas manuales con SD
  reales.
- **Aceptación manual:** SD real con ArkOS y otra con EmuELEC para fase 1; operaciones de
  backup, restauración y flasheo en SD real para fase 2.

## 10. Criterios de aceptación

### Fase 1

- Detectar correctamente los cinco perfiles de SO sobre sus fixtures sin modificar la SD
  durante el escaneo.
- El inventario coincide con el fixture, agrupa formatos multiarchivo como una ROM y
  señala las incompletas.
- Añadir, eliminar, restaurar, renombrar, agrupar y convertir son atómicos, muestran plan
  previo, permiten cancelación segura y ofrecen deshacer verificable cuando corresponde.
- El `gamelist.xml` generado es válido y conserva los campos del usuario; los medios se
  ubican en las rutas del perfil.
- El historial persiste entre reinicios y no permite deshacer si el dispositivo o los
  archivos ya no coinciden.
- El helper rechaza rutas fuera del montaje, dispositivos no autorizados, discos del
  sistema y peticiones sin confirmación válida.
- Prueba manual satisfactoria con una SD real de ArkOS y otra de EmuELEC.

### Fase 2

- Todo flasheo valida checksum/integridad cuando existe, muestra plan, verifica la
  escritura y rechaza discos del sistema.
- Un backup completo restaurado reproduce una SD equivalente verificada por checksum.
- La copia ligera restaura ROMs, partidas guardadas, BIOS y configuración.
- "Restaurar a fábrica" deja la SD vacía y lista para una instalación limpia, o instala
  la imagen local elegida, siempre con confirmación reforzada.

## 11. Distribución

- Paquetes **RPM**, **DEB** y **AppImage** generados con Tauri.
- El helper privilegiado se incluye en los paquetes nativos junto con su política polkit;
  en AppImage se documenta el requisito de invocarlo mediante `pkexec`.
- La aplicación se distribuye para Linux de escritorio; no requiere servicios en ejecución
  permanente.
