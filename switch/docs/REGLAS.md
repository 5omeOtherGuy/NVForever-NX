# Reglas de trabajo (leer al empezar cada tarea)

1. Verificar antes de concluir. Antes de proponer un arreglo o elegir entre dos causas, mostrá la evidencia
   que decide: archivo:línea de la cabecera o del código, y el texto exacto del error. Si no la tenés,
   buscala. No adivines y no presentes una hipótesis como hecho: decí "hipótesis" y cómo se comprueba.
2. Fuente de verdad. Para tipos y structs de C en la Switch manda libnx (/opt/devkitpro/libnx/include);
   después newlib de devkitA64. Las cabeceras están en la imagen podman bevy-horizon-toolchain:local.
   Para versiones de crates manda engine/Cargo.lock; para la API de Bevy/wgpu, el código fuente de esa
   versión en el registro de cargo.
3. Log fresco. Después de cada cambio, corré el check/build de nuevo y citá el log de ESA corrida. Nunca
   razones sobre un log anterior a tus cambios.
4. Pasos chicos con criterio de terminado. Cada paso tiene: objetivo, terminado cuando (con la salida real
   que lo muestra) y nota en docs/pasos/NN.md. Un cambio por vez.
5. Corte. Si aparece algo fuera del paso actual, pará y contame antes de seguir. No abras frentes nuevos con
   el actual a medias.
6. Informe al terminar: qué hiciste, la evidencia, qué NO probaste y el próximo paso concreto. Si preguntás
   "¿le doy?", decí qué harías y por qué.
7. Recursos: el equipo tiene 2 núcleos y 7,3 GB. Un build a la vez, JOBS=1 o 2, en segundo plano con
   systemd-run --user --scope -p MemoryHigh=5G -p MemoryMax=7G, y no lo cortes. Si otro build (nv-rs,
   podman) está corriendo, esperá.
8. Consola <IP de la consola> (sys-agent :6000 con scripts/sysagent.py y SYSAGENT_HOST=<IP de la consola>; FTP :6001):
   un juego por vez; si corre el título 054DCC5409B5A000 (nv-rs) no toques nada; sólo escribís en
   sdmc:/switch/nvforever-dk3d/; no borres /switch/deko3d.log; no lances nada sin avisar «listo para abrir».
9. No tocar: ~/.config/freebuff-desktop/local-projects/…/nv-rs-deko3d (es el port de nv-rs), los datos del
   juego (sólo lectura, no entran al repo), sudo. GPL-3: conservá LICENSE/LEGAL.md.
