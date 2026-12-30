# SEP virtual en macOS Golden Gate

## Decisión de arquitectura

Para J473 conviene ampliar el SEP de Stambha. En la configuración alojada
que se ha examinado, QEMU ejecuta el entorno x86-64 y Stambha presenta
el SoC al invitado arm64. El dispositivo está implementado en
[`stela-soc`](src/sep.rs). Crear otro periférico PCI en
QEMU no conectaría a los controladores de macOS con ese segundo dispositivo.
La máquina [VMApple de QEMU](https://github.com/qemu/qemu/blob/master/docs/system/arm/vmapple.rst)
es otra plataforma. Portar el modelo a QEMU nativo requeriría proporcionar
allí el árbol de dispositivos, interrupciones, DMA y ciclo de vida equivalentes.

Esta evaluación distingue el código local en `272e3b7c6` de la imagen EFI
que arrancó la VM. Las pruebas del repositorio no acreditan qué revisión
exacta de cada módulo contiene una imagen instalada.

## Soporte de usuario añadido después del diagnóstico

El cambio `63aa662d1` añade la creación y la firma de referencias P-256 de
usuario de clase 10, tipo 4. La [política](src/sep/keystore/user_reference.rs)
exige una bolsa de claves vinculada que ya se haya desbloqueado en ese arranque.
Tras bloquear de nuevo la sesión, la clase 10 sigue disponible. El primer
desbloqueo vuelve a ser necesario al cargar la bolsa en otro arranque.
El modelo acepta la política predeterminada y un conjunto de permisos
explícitos incondicionales para uso de clave privada. No traduce las
condiciones de presencia, biometría o contraseña a permisos incondicionales.
La referencia autentica la política, la clase y la clave pública. Su raíz
depende del dispositivo, del usuario y de la bolsa. Las claves de usuario
no entran en la ruta de atestación del sistema.

La [prueba de macOS](../../guest/sep/CheckP256.swift) se ejecuta en una
sesión desbloqueada con `swift CheckP256.swift`. Prueba las dos políticas,
verifica una firma, rechaza un mensaje distinto y vuelve a firmar tras abrir
la referencia opaca. No almacena la referencia ni necesita una cuenta de Apple.

## Pruebas en Windows 11 y macOS 27.2.1

Se compiló `stela-boot` en modo release para `x86_64-unknown-uefi` con
`hosted-reims-graphics`. Se conservó la configuración de arranque J473 y el
disco del invitado. Reims-Go ejecutó las dos imágenes con 8192 MiB de RAM.
El ensayo de CryptoKit se ejecutó en línea mediante `swift -e`, con claves
temporales distintas para cada política.

En la primera imagen, la política predeterminada permitió crear, firmar,
rechazar el mensaje alterado y volver a firmar tras reabrir la clave.
Con `privateKeyUsage`, la creación devolvió `CryptoTokenKit -3`. El SEP
registró los cinco permisos en el orden `ock, odel, osgn, oa, okd`.
La revisión `3985c0c91` admite cualquier orden del conjunto interno y exige
que cada permiso aparezca una sola vez. Las pruebas de `stela-soc` pasaron
en debug y release, con 1766 aciertos, 79 omitidas y ningún fallo por modo.

La segunda imagen, `stambha-user-p256c.img`, arrancó el 27 de diciembre de
2026 a las 02:29 CET. Su SHA-256 es
`03477ae083c1642c46e98bb2fd30d0a2697050571ab3070b9a04076d9e47e9af`.

| Control en CryptoKit | Predeterminada | `privateKeyUsage` |
| --- | --- | --- |
| Creación | Correcta | Correcta |
| Firma válida para el mensaje original | Sí | Sí |
| Firma válida para otro mensaje | No | No |
| Segunda firma válida tras reabrir la referencia | Sí | Sí |

Hasta las 02:34:37 no hubo rechazos del constructor de clase 10, tipo 4.
Aparecieron nueve de clase 8, tipo 10, antes de pedir la prueba de App Store.
No se ha establecido una relación de estas solicitudes con ADI.

### Repetición del intento de App Store

El usuario volvió a recibir el error desconocido. Entre las 02:34:38 y las
02:37:51 CET del 27 de diciembre de 2026, el registro unificado filtrado
por `akd` y `adid` mostró 12 respuestas HTTP 200 al inicio, 12 éxitos de
`ADIProvisioningStart` y 12 fallos de `ADIProvisioningEnd` con `-43004`.
También hubo siete respuestas 503 al inicio y 38 fallos de
`ADIGetIDMSRouting` con `-45061`. Son eventos del sistema, incluidos posibles
reintentos automáticos. Los intervalos de las dos mediciones son distintos.

Desde el arranque hasta el fin de esa ventana solo se observaron 15 rechazos
`sks 0x22` de clase 8, tipo 10. Después de la ventana hubo también solicitudes
rechazadas de clase 10, tipo 0. Ninguna corresponde a la clase 10, tipo 4.
La reparación de la firma P-256 local es insuficiente para resolver el error.
Los resultados no identifican la comprobación que falla en ADI, ni demuestran
un rechazo de certificados por el servidor. No se modificó la autenticación.

## Capacidades y límites de la versión inicial

| Área | Evidencia disponible | Límite |
| --- | --- | --- |
| Transporte | [Montaje](../stela-runtime/src/machine/mount.rs) de rangos MMIO, líneas AIC y flujo DART del SEP. El buzón ASC usa el endpoint 0 y [tramas de 8 bytes](src/sep/message.rs) con servicio, etiqueta, operación, parámetro y dato. | J473 usa `iop-sep,ascwrap-v4` e `iop-nub,sep`. La interfaz auxiliar sigue sin modelar. |
| Arranque | [SEPROM y sepOS](src/sep/firmware.rs) implementan el protocolo del procesador principal. [sepOS](src/sep/os.rs) valida la memoria compartida, notifica actividad y anuncia nombres y capacidades. | Stambha aplica su propia política al contenedor. El mensaje de aceptación de IMG4 del controlador no prueba que se ejecute el firmware privado de Apple. |
| Servicios | `sks` atiende parte de AppleKeyStore, `scrd` los contextos y políticas de AppleCredentialManager, `pnon` BootPolicy y `xarm`/`xars` xART. Los búferes externos se transfieren por DMA. | Que se publique un servicio solo prueba el descubrimiento. Hay operaciones, formatos y políticas sin implementar. |
| Claves | [Raíces propias](src/sep/keys.rs) y derivación separada por finalidad mediante HMAC-SHA-256. Hay referencias P-256 de clase 13, firma de resúmenes y [firma local de referencias](src/sep/keystore/system_key.rs). | La firma relaciona dos claves de Stambha. No incluye certificados de fábrica. La [referencia P-384 de usuario](src/sep/keystore/user_reference.rs) solo implementa la creación de clase 10, tipo 7 con política predeterminada tras el primer desbloqueo. |
| Aleatoriedad | El [arranque](../stela-boot/src/entropy.rs) obtiene una semilla de 256 bits del RNG UEFI o de RDSEED/RDRAND con comprobaciones. [ChaCha20](../stela-crypto/src/random.rs) alimenta el modelo. La operación de control 54 devuelve 32 bits a XNU. | Se depende del anfitrión y del hipervisor. Un mensaje de resiembra de XNU no certifica el generador. La petición de autoprueba del SEP se rechaza. |

### Persistencia y seguridad

[El estado](src/sep/state.rs) se inicializa en un área
virgen de la partición de estado de la máquina. Las raíces se vinculan al
ECID. Sin partición hay un modo volátil. El [almacén de nonces](src/sep/store.rs)
autentica sus registros y [alterna dos bancos](src/sep/store/persist.rs)
para tolerar escrituras incompletas.

**La persistencia actual no ofrece confidencialidad frente al anfitrión.**
El registro de raíces lleva una suma de comprobación y guarda las raíces
sin cifrar en esa capa. Una copia íntegra del medio puede duplicar el estado
o retroceder ambos bancos. El ECID y la suma de comprobación no son secretos.
La memoria de Stambha tampoco tiene el aislamiento de un
[Secure Enclave físico](https://support.apple.com/guide/security/the-secure-enclave-sec59b0b31ff/web).

Para proteger datos en reposo, el siguiente paso es definir un proveedor
de claves por VM fuera de la imagen, con una clave de protección custodiada
por el sistema anfitrión o un TPM. El formato versionado debe cifrar y
autenticar las raíces mediante una biblioteca mantenida, vincularlas a la VM,
permitir una migración atómica y fallar sin regenerar claves al perder
el proveedor. Hay que distinguir restauración, clonación y migración.
Un clon independiente necesita aprovisionamiento propio y migración explícita
de datos. Cambiar las raíces bajo una instalación existente puede impedir
abrir sus claves. Para detectar retrocesos completos se necesita un contador
de confianza fuera de la instantánea. Una restauración también debe renovar
la entropía antes de generar más claves. Nada de ello aísla por sí solo
las operaciones de un administrador del anfitrión en ejecución.

### Confianza remota

Apple documenta que [iCloud en máquinas virtuales con Virtualization.framework](https://developer.apple.com/documentation/virtualization/using-icloud-with-macos-virtual-machines)
usa una identidad por VM derivada del Secure Enclave del Mac anfitrión en
la configuración admitida. En otro servicio, la
[atestación de dispositivos gestionados](https://support.apple.com/guide/security/managed-device-attestation-sec8a37b4cb2/web),
Apple emite certificados encadenados a una raíz de confianza de Apple.
Una clave local puede firmar correctamente sin tener esa procedencia.
Ninguno de esos dos documentos especifica los controles internos de
ADIProvisioningEnd en App Store. Tampoco establece que ese flujo use
la atestación de dispositivos gestionados.

## Diagnóstico inicial de App Store

En la VM de prueba, `sw_vers` informó macOS **27.2.1 (26B131)**.
El nombre de la VM hacía referencia a Tahoe. El kernel fue Darwin
27.2.0 y el modelo de arranque J473DEV. Se observó el intento del usuario
en App Store sin volver a enviar sus credenciales. La interfaz solo indicó
un error desconocido.

| Momento | Observación | Interpretación |
| --- | --- | --- |
| Arranque | RNG UEFI, estado del SEP en partición, `SEP/OS is alive`, endpoint de AppleCredentialManager habilitado y resiembra completada. | El invitado descubrió y usó el dispositivo virtual. |
| Antes del intento | El emulador ya indicaba comandos de keystore sin implementar, entre ellos `0x51` y `0x23`. | Un aviso genérico aparecía también durante el arranque. |
| 22:34:24.748 a 22:34:25.506 | El registro unificado de `akd` dio HTTP 200 para el inicio, éxito de `ADIProvisioningStart` y fallo de `ADIProvisioningEnd` con `-43004`. | La respuesta 200 solo corresponde al inicio. El registro no identifica la comprobación que falló al terminar. |
| 22:34:27 a 22:34:28 | Se repitió la secuencia 200, inicio correcto y `-43004`. | El fallo se reprodujo antes del primer 503 observado. |
| Desde aproximadamente las 22:34:32 | Se registraron nueve rechazos `sks 0x22`, operación `oc`, clase 10, tipo 4. El selector 43 de AppleSEPKeyStore dio `e00002bc` a `ctkd`. | CryptoTokenKit tiene una incompatibilidad local. El primer fallo ADI precedió a estos rechazos. |
| 22:37:54 a 22:37:58 | Más fallos de finalización con `-43004` sin nuevos rechazos de ese tipo en el puerto serie. | No se observó una relación uno a uno. |
| Aproximadamente 22:38:39 | Siete rechazos adicionales de clase 10, tipo 0, asociados a `secd`. | Son otra forma de solicitud y quedan fuera de la ventana del recuento. |

Entre las 22:34 y las 22:38 del 26 de diciembre de 2026 (CET), el registro
unificado mostró **21** respuestas 200 de inicio, **21** inicios correctos,
**21** fallos de finalización con `-43004` y **25** respuestas 503 al inicio.
También se contaron 92 errores `-45061` en `ADIGetIDMSRouting`, algunos
anteriores al primer inicio correcto. Son eventos del sistema y pueden incluir
reintentos de varios clientes. Los 503 por sí solos
no identifican una política de limitación. Varios registros pueden envolver
el mismo error, de modo que contar las menciones de `-43004` lo sobredimensiona.

El recuento se puede repetir mientras macOS conserve ese intervalo de
registro. Este filtro solo muestra nombres de operaciones y resultados.

```sh
/usr/bin/log show --start '2026-12-26 22:34:00' --end '2026-12-26 22:38:00' \
  --info --style compact --predicate 'process=="akd" or process=="adid"' |
  grep -Eio 'ADIProvisioningStart succeeded|ADIProvisioningEnd failed[.] Error: -[0-9]+|ADIGetIDMSRouting failed.? Error: -[0-9]+|Start provisioning response code: [0-9]+' |
  sort | uniq -c
```

Se contrastaron los PID del controlador con el nombre y la hora de inicio
de los procesos de la misma sesión. Las horas del puerto serie corresponden
a la recepción en el anfitrión, con sondeo de un segundo y posible retardo
de búfer. Las de `akd` son del reloj del invitado. El controlador y el SEP
tienen espacios de numeración diferentes. El selector decimal 43 no identifica
el comando SEP `0x43`. Algunas negativas solo se registran una vez por comando.
La ausencia de un aviso no demuestra que no hubiera llamadas.

**Conclusión causal.** La hipótesis de ausencia total del dispositivo
queda descartada en esta ejecución. Sigue abierta una dependencia indirecta
de una función incompleta o de estado previo. No se encontró una definición
pública de Apple que traduzca `-43004` a un fallo SEP o a un rechazo de
certificación. Un [informe independiente en iOS](https://github.com/akshaynexus/OneiOS/blob/main/docs/userland.md)
describe una secuencia similar. No permite atribuir la misma causa a macOS.
Falta identificar la primera operación fallida entre el inicio correcto y
la devolución de ADI, incluidos los resultados locales de `adid` y del
intercambio de finalización.

## Pruebas que se pueden repetir sin cuenta

En el repositorio, con la cadena de Rust y las dependencias disponibles,
las pruebas se ejecutan sin la VM ni los discos del usuario.

```sh
cargo test --locked --offline --release -p stela-soc --lib
cargo test --locked --offline -p stela-runtime --lib
```

La ejecución local pasó 1761 pruebas de `stela-soc` y 370 de
`stela-runtime`. Se omitieron 79 y 1 respectivamente. Dentro de la primera
suite, 196 pruebas de `sep::` pasaron y cinco quedaron sin ejecutar por
depender de binarios de referencia o de OpenSSL en una ruta Unix. También
pasó la prueba de máquina que llega a la notificación de sepOS activo
desde MMIO. La [prueba de identidad persistente](src/sep/os/tests.rs)
lee la clave pública por DMA, reconstruye sepOS desde un disco de RAM sin
volver a generar raíces y comprueba que otro disco aprovisionado de forma
independiente con el mismo ECID de prueba da una identidad distinta.
No simula la copia de un disco ya aprovisionado.

Dentro de macOS, ejecutar con Swift el siguiente ensayo de
[creación P-256](https://developer.apple.com/documentation/cryptokit/secureenclave/p256/signing/privatekey/init%28compactrepresentable%3Aaccesscontrol%3Aauthenticationcontext%3A%29).
Emplea claves temporales, sin exportar ni imprimir el material de clave.

```swift
import Foundation
import CryptoKit

let message = Data([1])
print(SecureEnclave.isAvailable)
do {
    let key = try SecureEnclave.P256.Signing.PrivateKey()
    print("created")
    let signature = try key.signature(for: message)
    print(key.publicKey.isValidSignature(signature, for: message))
} catch {
    let failure = error as NSError
    print(failure.domain, failure.code)
}

let software = P256.Signing.PrivateKey()
let signature = try software.signature(for: message)
print(software.publicKey.isValidSignature(signature, for: message),
      software.publicKey.isValidSignature(signature, for: Data([2])))
```

En 26B131, ejecutado en dos invocaciones, se obtuvo `true` para la
disponibilidad y después `CryptoTokenKit -3` **antes de crear la clave**.
El control de software dio `true false`. No se llegó a probar la firma con
el SEP desde CryptoKit. Al mismo tiempo el puerto serie informó del selector
43 en `ctkd` y del rechazo de `oc` de clase 10, tipo 4 por esperar P-384.
El campo `ed` tenía 20 bytes en el ensayo. En los nueve rechazos anteriores
de tipo 4 tenía 60 bytes y el motivo era un parámetro de usuario inesperado.
Que el tipo coincida no permite equiparar las políticas ni los solicitantes.

## Solicitudes de clase 8 y clase 10 en 26B131

Con la imagen anterior, el PID del selector 43 correspondía a `ctkd` para
la clase 8 y a `secd` para la clase 10 de tipo 0. Se compararon solicitudes
de creación con claves temporales en la misma sesión de macOS.

| API del invitado | Clase | Tipo observado |
| --- | --- | --- |
| Security, tipo 109, Kyber‑768, accesibilidad `dk` | 8 | 9 |
| Security, tipo 109, Kyber‑1024, accesibilidad `dk` | 8 | 10 |
| CryptoKit, SecureEnclave.MLKEM768, desbloqueada en este dispositivo | 9 | 13 |
| CryptoKit, SecureEnclave.MLKEM1024, desbloqueada en este dispositivo | 9 | 14 |

La [prueba de Kyber](../../guest/sep/CheckKyber.swift) solo examina la
longitud de la parte pública. Falló en el firmware anterior. Los mensajes
de `KyberObjCAdapter` de `identityservicesd` fueron una pista para elegir
las pruebas. La correspondencia se verificó con los constructores locales.

La implementación `d3dcf0be7` cubre clase 8 tipo 10 y clase 10 tipo 0 con
`dacl` incondicional. La primera usa la variante Kyber‑1024 de libcrux.
El tipo 0 se modela como referencia simétrica para proteger claves de
elemento de 32 bytes mediante AES‑256‑GCM. Esta interpretación concuerda con
el uso de `key_type_sym` en [SecDbKeychainItemV7](https://github.com/apple-oss-distributions/Security/blob/main/keychain/securityd/SecDbKeychainItemV7.m).
Se exigen la bolsa vinculada y el primer desbloqueo en ambos casos. Esto
restringe la disponibilidad de clase 8 antes del primer desbloqueo. No se
conceden políticas condicionadas ni grupos no implementados.

En Windows se probaron la encapsulación y desencapsulación, la protección
y recuperación de claves de elemento, el rechazo de alteraciones y la
separación por bolsa. La comprobación de cada operación desde macOS requiere
que el invitado la solicite con un formato reconocido.

La compilación UEFI con Rust 1.99.1 falló durante la optimización con
`STATUS_INTEGER_DIVIDE_BY_ZERO`. Los scripts de libcrux activaban SIMD256
automáticamente en x86-64. La configuración de `b7662feb5` selecciona el
código portátil y permitió compilar con el perfil release habitual. Pasaron
1770 pruebas del SoC, 205 de ellas del SEP, con 79 omitidas. La imagen
`stambha-user-ky4.img` arrancó a las 03:05 CET del 27 de diciembre con
8192 MiB. SHA-256 de la imagen
`9ed521f5d0777a6828ce5d9e61f1e3edbaf438372dee87af56f5d3d3cd2b26dd`.

Con este firmware, la prueba en línea equivalente a `CheckKyber.swift`
devolvió `Kyber1024 public bytes 1568`. Hasta las 03:11:27 CET no aparecieron
rechazos de `sks 0x22` ni fallos del selector 43. El alta de una referencia
y la lectura de la parte pública son comprobaciones distintas de la
desencapsulación de mensajes.

### Resultado de App Store con el nuevo firmware

El usuario confirmó el mismo error desconocido. De 03:11:27 a 03:14:32 CET,
`akd` y `adid` registraron siete respuestas HTTP 200 al inicio, siete éxitos
de `ADIProvisioningStart`, siete fallos de `ADIProvisioningEnd` con `-43004`,
dos respuestas 503 al inicio y 18 fallos de `ADIGetIDMSRouting` con
`-45061`. Estos recuentos incluyen reintentos del sistema. El puerto serie
no mostró ningún rechazo de `sks 0x22` ni fallo del selector 43 desde el
arranque hasta las 03:17:26. Dos fallos del selector 49 correspondían a
`sharingd`. Se observó el comando 0x27 sin implementar junto a ellos.

La traza de rechazos no confirma si `secd` solicitó el tipo 0 en esta
sesión. Una prueba adicional de IPC sintético para `sks 0x22` completó
creación, cifrado, recarga de la bolsa y descifrado solo tras desbloquearla
(1771 pruebas activas en debug, 79 omitidas). No confirma el formato de
todas las llamadas posteriores de macOS. El experimento demuestra que
el error ADI puede ocurrir sin los rechazos investigados. No identifica
el control que falla ni demuestra una exigencia de certificación remota.

## Relación entre el enrutamiento y la finalización de ADI

Los días 26, 27 y 28 de diciembre de 2026 se contaron eventos de `akd` y `adid` en la
VM de macOS 27.2.1 sobre Windows 11. El filtro separa mensajes de operación
y errores anidados para no sumar varias veces un mismo fallo. Las ventanas
están en hora local CET. Incluyen reintentos automáticos de varios clientes.

| Imagen y ventana | Routing −45061 | HTTP 200 | HTTP 503 | Start correcto | End −43004 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Inicial, 26 de 22:34:00 a 22:38:00 | 92 | 21 | 25 | 21 | 21 |
| p256c, 27 de 02:34:38 a 02:37:51 | 38 | 12 | 7 | 12 | 12 |
| ky4, 27 de 03:05:29 a 03:11:27, antes del intento | 42 | 13 | 8 | 13 | 13 |
| ky4, 27 de 03:11:27 a 03:14:32, intento en App Store | 18 | 7 | 2 | 7 | 7 |
| ky4, 27 de 03:14:33 a 03:21:30, después del intento | 12 | 2 | 4 | 2 | 2 |
| ky4, 28 de 00:12:45 a 00:15:45, nuevo arranque sin pedir otro inicio | 14 | 5 | 2 | 5 | 5 |
| ky4, 28 de 00:15:45 a 00:19:00, continuación | 60 | 17 | 13 | 17 | 17 |
| **Total** | **276** | **77** | **61** | **77** | **77** |

En los intervalos cortos se observaron dos mensajes `ADIGetIDMSRouting failed! Error: -45061` antes de cada respuesta de inicio. Esto describe
el orden del registro. No permite atribuir los mensajes al mismo cliente,
contar solicitudes de red de enrutamiento ni identificar reintentos del usuario.
No se usan identificadores de transacción ni datos de cuenta.

En la ventana de App Store del día 27, a las 03:11:38.541 y 03:11:39.107
falló el enrutamiento. A las 03:12:25.950 llegó HTTP 200, a las 03:12:26.034
se confirmó el inicio y a las 03:12:26.578 falló la finalización. Los 503
llegaron a partir de las 03:14:10.370. En las líneas con un error subyacente
de ADI, nueve menciones de `-45061` coincidieron con `AKAnisetteError -8025`
y 22 de `-43004` con `-8004`. Esas menciones se excluyeron del recuento.

El patrón es compatible con que falte un estado de aprovisionamiento utilizable.
El fallo de enrutamiento precede tanto a respuestas 200 como a 503.
La finalización falla incluso tras un inicio correcto. Los registros no
indican qué comprobación falla ni prueban una denegación de certificación,
un problema de DNS, la pérdida de un archivo o un defecto concreto de SEP.
Se conservó la configuración de la VM, sin borrar datos de aprovisionamiento
ni reemplazar autenticación o identidades.

### Revisión de la comunidad

Se revisaron los 200 commits más recientes de la rama principal hasta
[`e574809a0`](https://github.com/garvitsurana271/stambha/commit/e574809a00fc263529fba430c65b85fd97c02cd8),
el historial del SEP, títulos y descripciones de 125 PR y 64 incidencias,
comentarios relevantes y las ramas y últimos 30 commits de la rama por
defecto de 14 forks seleccionados entre los 90 visibles en la API.
No se encontró un arreglo reproducible para los dos códigos en esa muestra.

- El [mantenedor de Stambha](https://github.com/garvitsurana271/stambha/issues/142#issuecomment-7908952804)
  confirmó el 21 de diciembre que el inicio de sesión seguía sin funcionar.
- La [PR 127](https://github.com/garvitsurana271/stambha/pull/127) aborda
  contraseñas locales y ya se había incorporado en `7fda0c6d9`. La
  [PR 105](https://github.com/garvitsurana271/stambha/pull/105) trata
  de las actualizaciones de macOS y BootPolicy.
- [Reims-Go 326](https://github.com/Nwflower/Reims-Go/issues/326#issuecomment-7888377765)
  menciona la atestación al hablar de ARM64. El comentario no documenta
  el significado de `-43004` ni una traza que lo atribuya a esa causa.

### Reproducción sin iniciar sesión

Desde el repositorio en el invitado, ejecutar mientras macOS conserve
el intervalo. El [script](../../guest/sep/adi.sh) usa el registro local y
[awk](../../guest/sep/adi.awk). No guarda el registro ni envía peticiones.

```sh
bash guest/sep/adi.sh '2026-12-28 00:12:45' '2026-12-28 00:15:45'
bash guest/sep/test-adi.sh
```

`afterRouting` cuenta respuestas 200 y 503, respectivamente, precedidas
por al menos un fallo de enrutamiento desde la respuesta anterior.
`twoRoutesBeforeResponse` exige exactamente dos. `triples` cuenta secuencias
200, inicio correcto y finalización con −43004. `gaps` avisa de secuencias
incompletas o intercaladas. Un cero no garantiza que macOS conserve todos
los mensajes. Se comprobó la hora de cada línea en macOS con un filtro independiente y se aplicó el mismo intervalo semiabierto en awk.
Al consultar el registro en vivo hasta las 00:15:45 se observaron líneas de las 00:19.
El filtro adicional descarta los registros fuera de ventana.
Esto corrige los recuentos iniciales de 90 y 36 fallos de enrutamiento, que pasan a 42 y 14.

### Errores de identidad virtual en Golden Gate

Se repitió el recuento en Terminal con log show y awk, sin leer argumentos
privados. Se contaron entradas de nivel E de akd con categoría
`[com.apple.AppleVirtualPlatform:Identity]` en formato compacto.

| Intervalo local | HTTP 200 | HTTP 503 | Secuencias 200 → Start → −43004 con dos errores de identidad entre Start y End |
| --- | ---: | ---: | ---: |
| 27 dic 03:11:27–03:14:32 | 7 | 2 | 7 |
| 28 dic 00:15:45–00:19:00 | 17 | 13 | 17 |

En las 39 respuestas hubo cuatro entradas de identidad entre el segundo
−45061 y la respuesta HTTP de inicio (`fourIdentityErrorsAfterRoutingPair`).
Las 24 secuencias completas tuvieron otras dos (`identityErrorsPerTriple`).
`outsideStartEnd` incluye las entradas previas a la respuesta y cualquier
otra entrada fuera de un Start reconocido tras HTTP 200. La agrupación
es temporal y puede mezclar clientes. Un 503 corta el flujo antes de End,
por lo que no sirve de control de finalización correcta.

En la muestra de las 03:12:26, akd registró ambas entradas a las .041,
adid registró A6 y A7 a las .549 y akd registró el fallo de End a las .578.
Los argumentos de AVPIdentity aparecen como privados. No hay un End
correcto para comparar ni un código público que identifique la propiedad
ausente. Tampoco se puede deducir un rechazo de certificación a partir
del HTTP de inicio. [Apple documenta la identidad de VM para iCloud](https://developer.apple.com/documentation/virtualization/using-icloud-with-macos-virtual-machines)
derivada del Secure Enclave del anfitrión Apple silicon. Esa descripción
no identifica los requisitos de ADI para App Store en este PC.

### Plataforma observada en Golden Gate 27.2.1 (26B131)

Ejecutar `bash guest/sep/platform.sh` en el invitado. La prueba consulta el
sistema actual, no el nombre del directorio de Reims-Go. Los recuentos
de clases IOKit no identifican por sí solos el paquete que las implementa.

* `kern.hv_vmm_present=1`, raíz J473DEV, un AppleARMPE activo y cero
  AppleVirtualPlatformARMPE. AppleKeyStore, AppleCredentialManager, BootPolicy
  y AppleSEPManager tienen una instancia activa cada uno.
* `localIdentity 1` comprueba la composición de los campos de /chosen que
  escribe stela-loader en apply_identity. No comprueba la procedencia de
  la clave del anfitrión, la persistencia ni la aceptación en un servidor.
* El Info.plist de AppleVirtualPlatform.kext requiere IOPlatformExpertDevice
  con IONameMatch AppleVirtualPlatformARM para AppleVirtualPlatformARMPE.
  El servicio activo indica AppleARM. El perfil Mac14,3 de Stambha arranca
  con un controlador de plataforma distinto. Cambiar solo el nombre del
  proveedor no implementaría los dispositivos que espera el controlador.
* El registro JSON identifica AppleVirtualPlatform.framework y la plantilla
  `AVPIdentity: %s:%d: %@`. Los argumentos permanecen privados. En
  [otro sistema](https://github.com/actions/runner-images/issues/10925)
  se publicó un error explícito de búsqueda de AppleVirtualPlatformARMPE.
  La coincidencia de categoría no confirma que sea el mismo error aquí.

### Dependencias de AppleVirtualPlatform en 26B131

Se consultaron las personalidades de IOKit con
`plutil -p /System/Library/Extensions/AppleVirtualPlatform.kext/Contents/Info.plist`.
Cada fila describe coincidencias de controladores de esta compilación.
El manifiesto no especifica el protocolo de mensajes ni qué clases invoca ADI.

| Clase | Proveedor o coincidencia | Instancias activas en J473DEV |
| --- | --- | ---: |
| AppleVirtualPlatformARMPE | IOPlatformExpertDevice, AppleVirtualPlatformARM | 0 |
| AppleVirtualPlatformHostInfo | AppleVirtualPlatformARMPE | 0 |
| AppleVirtualPlatformPCIE | AppleARMIODevice, pcie,vmapple1 | 0 |
| AppleVirtIOPCITransport | IOPCIDevice | 0 |
| AppleVirtualPlatformIdentityVirtioMessenger | AppleVirtIOTransport | 0 |
| AppleVirtualPlatformIdentityService | AppleVirtualPlatformIdentityMessenger | 0 |
| AppleVirtualPlatformProvisioningMessenger | AppleVirtIOTransport | 0 |
| AppleVirtualPlatformProvisioningService | AppleVirtualPlatformProvisioningMessenger | 0 |

El invitado tampoco registró IOPCIDevice ni AppleVirtIOTransport. El nodo
apcie de IODeviceTree conservaba name, device_type y reg sin compatible.
Esto concuerda con [hide_unmodeled](../stela-loader/src/devices.rs), que
el cargador aplica antes de entregar el árbol al invitado. El controlador
PCI del anfitrión x86 no proporciona por sí mismo un bus al SoC emulado.
Conservar compatible sin implementar el controlador expondría registros
sin respaldo a macOS. El perfil J473DEV sigue sin cambios.

La ausencia de HostInfo y la de los servicios VirtIO son observaciones
distintas. Ninguna demuestra qué generó los mensajes privados de AVPIdentity.
La prueba de clases no valida transacciones, credenciales ni confianza remota.

### Transporte de ensayo en stela-soc

[virtio_pci](src/virtio_pci.rs) implementa el lado dispositivo de una
función PCI moderna siguiendo un subconjunto de [Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html).
Incluye configuración PCI, BAR0, negociación VERSION_1, una cola dividida
de hasta 64 entradas, notificación e INTx. Admite como máximo un segmento
de lectura seguido de uno de escritura por petición. Los accesos DMA
requieren una ventana ya traducida y exclusiva. El eco de prueba solo
existe en los [tests](src/virtio_pci/tests.rs).

El [puente de prueba](src/virtio_pci/bridge.rs) admite una función en
00:00.0, configuración ECAM, acceso por BAR0 y una línea INTx dedicada.
El puerto DMA de Stambha traduce una ventana exclusiva de 4096 bytes por
flujo. El productor debe permanecer detenido durante la transferencia.
El puente comprueba los permisos, publica el índice de completados al
final y exige reiniciar el dispositivo si la operación falla.

La opción de firmware `virtio-pci-probe` ejecuta una
[autoprueba aislada](src/virtio_pci/bridge/probe.rs) tras inicializar el
asignador. El modelo DART T8110 recorre dos niveles de tablas en el flujo
1. La dirección de E/S 0x02004000 se traduce a 0x800008000 de la RAM de
ensayo. El dispositivo recibe cuatro bytes y contesta otros cuatro. El
ensayo comprueba el anillo de completados y los dos flancos en la entrada
del registro de interrupciones de Stambha. La línea y las direcciones
solo pertenecen al ensayo. No se toca la memoria de macOS.

El perfil J473DEV aún no publica esta función en el árbol de dispositivos.
Queda modelar el controlador de puerto de la placa, sus registros de
energía y enlace, las ventanas salientes y el mapa de flujos y líneas
reales. Las coincidencias del Info.plist no especifican las colas, los
mensajes, los estados de error ni la autoridad que respalda cada servicio.
No se anuncian servicios de identidad o aprovisionamiento a macOS.

Para repetir el ensayo independiente desde la raíz en Windows:

```powershell
cargo test --locked --release -p stela-soc --lib virtio_pci
cargo check --locked -p stela-soc --no-default-features --target x86_64-unknown-uefi
cargo build --locked --release --manifest-path crates/stela-boot/Cargo.toml --target x86_64-unknown-uefi --features hosted-reims-graphics,virtio-pci-probe
```

En Windows 11 pasaron las siete pruebas de `virtio_pci`, incluido el
rechazo de un flujo incorrecto y el bloqueo tras un fallo de DMA.
El 28 de diciembre, la VM de Golden Gate arrancó con 8192 MiB y la
imagen `stambha-pci-probe-v1.img`. Antes de Darwin 27.2.0 se registró
`STELA PCI PROBE isolated ECAM+DART+VirtIO+INTx Ok(())`. Este resultado
solo valida la ruta de ensayo en UEFI. No acredita enumeración PCI en
IOKit, entrega de una IRQ a XNU ni cambios en el aprovisionamiento ADI.

Tras iniciar sesión local en 27.2.1 (26B131), IOKit seguía mostrando
cero instancias activas de IOPCIDevice y AppleVirtIOTransport. Entre
01:43:00 y 01:46:38 del 28 de diciembre, akd registró tres respuestas
de inicio HTTP 200, dos 503, tres finales con −43004 y ningún final
correcto. Fue actividad en segundo plano. No se repitió el inicio de
sesión del App Store ni se ensayó un canal de identidad operativo.

### Ensayo de enumeración PCIe con J473DEV

La opción de firmware `j473-pcie` activa la autoprueba anterior y un
[controlador experimental](src/virtio_pci/bridge/j473.rs) en el bus de
dispositivos de la máquina. En la compilación 26B131, la personalidad
AppleT8112PCIe del invitado busca un AppleARMIODevice con IONameMatch
`apcie,t8112`. Se repone esa propiedad en /arm-io/apcie solo al reconocer
las bases de configuración, controlador y puerto 0 y los cuatro vectores.
La opción está desactivada de forma predeterminada.

El mapa sigue el árbol de Golden Gate y se contrastó con
[t8112.dtsi](https://github.com/torvalds/linux/blob/master/arch/arm64/boot/dts/apple/t8112.dtsi)
y [pcie-apple.c](https://github.com/torvalds/linux/blob/master/drivers/pci/controller/pcie-apple.c).
El modelo ofrece una cabecera de puente sintética en el bus cero,
una función de ensayo VirtIO 1af4:107f detrás del puerto 0 y una ventana
de memoria de 32 bits desde 0x6c0000000 hacia 0xc0000000 en PCI. Los
registros de ajuste sin semántica conocida conservan los bits escritos.
No se simulan las características eléctricas del enlace.

Hasta la imagen 10, la función permite comprobar la enumeración y los registros comunes.
No hay backend de servicio ni cola conectada a la RAM del invitado.
Las transacciones de datos por DART siguen limitadas al ensayo privado.
El registro serie cuenta accesos por dirección y sentido sin contenido.

La primera imagen se detuvo durante la colocación por solapamiento de
regiones, antes de XNU. La segunda deja la región de tejido AXI a su
modelo original y conserva los propietarios de los bancos auxiliares.
El espacio ECAM y la ventana saliente requieren regiones libres.

La segunda imagen inició AppleEmbeddedPCIE pero XNU agotó el tiempo
de espera en el puerto wlan. El árbol original de 26B131 describe tres
puentes y tres DART PCIe. Sus mappers carecen de reg y las funciones de
los puentes solicitan SID dinámicos. La tercera imagen intentó activar
esos mappers como estáticos y el validador del cargador rechazó la
configuración antes de XNU. Se mantienen los tres DART y los puentes
sin publicar los mappers de los periféricos ausentes. El puerto 0 pasa a
activación automática porque su función de ensayo no tiene controlador WLAN.

En la cuarta imagen, XNU inició los tres puentes y esperó en 0x680080000
hasta agotar el tiempo. El reloj común del PHY requiere los mismos acuses
que los carriles individuales, como documenta
[m1n1](https://github.com/AsahiLinux/m1n1/blob/main/src/pcie.c).
Tras implementarlos, la quinta imagen alcanzó ECAM. El controlador leyó
0x69000006c y se detuvo en setMaximumLinkSpeed al obtener un límite cero.
Se completaron los campos de velocidad de PCI Express para un enlace
x1 Gen1, incluida la máscara de velocidades de Link Capabilities 2.

Las imágenes 6 y 7 superaron la lectura de velocidad pero XNU agotó el
tiempo de espera de apcie (60 s). En la séptima se implementaron la
máscara directa, el estado pendiente con borrado al escribir un uno y
la interrupción de cambio de enlace del puerto 0 hacia AIC 781. La prueba
local comprueba la entrega al desactivar la máscara y la retirada tras
el acuse. En la VM, la última lectura registrada fue 0x682010030, en
el banco auxiliar del puerto 1. No se observó acceso a la función VirtIO.

La octava imagen conserva el mapa físico de cuatro puertos y publica
solo el puente 0 y su proveedor DART en el árbol preparado. Se retiran
las ramas de USB y Ethernet sin pareja de enlace y sus referencias en
el inventario de preparación. Las pruebas desde la quinta imagen usan
capas QCOW2 independientes sobre system.raw con 8 GiB de RAM.

Con la octava imagen, IOPCIConfigurator terminó con cinco puentes y un
dispositivo. La traza incluye la lectura del identificador en 0x690100000
(01:00.0), el recorrido de capacidades y el dimensionamiento de los BAR.
Después AppleEmbeddedPCIE se detuvo con Invalid timeout mem offs
(0x21e8, 0x21ec). En el árbol de 26B131, mem-io-timeout de wlan y
bluetooth-pcie especifica exactamente ese intervalo de cuatro bytes,
fuera de BAR0 de VirtIO (4096 bytes). La novena imagen conserva las
rutas y referencias de las ranuras, omite ese intervalo específico de
las radios y solo responde en ECAM por el puente con proveedor activo.

La novena imagen terminó la configuración con dos puentes y un dispositivo,
sin el error de intervalo. A los 60 s de espera en wlan se produjo un
kernel panic. En la décima, el árbol describe una sola función pci1af4,107f
en la dirección original de la función cero. De la ranura se conservan
el tipo, la dirección y el formato de celdas. La función de prueba carece
de los ajustes de energía, referencias DMA y rangos de espera de las radios.

Resultado de la imagen 10 con Golden Gate 27.2.1 (26B131), 8 GiB y
una capa temporal nueva. La consola serie mostró `apcie[0:pci1af4,107f]`,
lecturas de ECAM en 0x690100000 y `PCI configuration end, bridges 2, devices 1`.
Tras entrar en el escritorio se ejecutaron estas consultas locales.

```sh
sw_vers
ioreg -r -c IOPCIDevice -d 1
ioreg -r -c IOPCIDevice -d 1 -l | grep -E '"(vendor-id|device-id)"'
```

IORegistry mostró el puente 1234:4730 y la función 1af4:107f como
`IOPCIDevice`, ambos `registered, matched, active, busy 0`. La lectura de
vendor-id y device-id corroboró los identificadores independientemente
del nombre del nodo. Esto valida la enumeración. Quedan fuera del ensayo
el enlace de un controlador de servicio, la transferencia de datos con
el invitado y el aprovisionamiento ADI.

### Cola de identidad local en J473DEV (imagen 11)

Con `j473-pcie`, la imagen 11 sustituye la función de ensayo 1af4:107f
por la función PCI 106b:1a0c indicada en IOPCIPrimaryMatch e
IOVirtIOPrimaryMatch de AppleVirtualPlatformIdentityVirtioMessenger
y su transporte en 26B131. Aprovisionamiento tiene otra coincidencia,
106b:1a11, que aquí no se publica. Los identificadores seleccionan
controladores y no contienen credenciales.

La [cola dividida](src/virtio_pci/live.rs) admite hasta 64 descriptores
y 4096 bytes por sentido y petición. Se requiere una sola entrada RID2SID
válida para el solicitante, bus mastering habilitado y traducción en el
DART del puerto 0. La tabla y las señales INTx siguen el modelo de
[pcie-apple.c](https://github.com/torvalds/linux/blob/master/drivers/pci/controller/pcie-apple.c).
El dispositivo publica el índice de completados al final. Un fallo de DMA
requiere restablecer la función. La autoprueba UEFI usa la misma ruta
con memoria privada, una identidad de prueba y una respuesta fragmentada.

El protocolo local de Stambha reconoce los ocho bytes 53 56 49 44 01 00
00 00 y devuelve esa cabecera y 32 bytes de SHA-256 sobre el dominio
`stambha/local-platform/v1` terminado en cero y el ECID virtual en little
endian. Solo identifica instalaciones con ECID propio y distinto de cero.
Clonar ese valor repite el identificador. No es secreto ni prueba posesión
de claves. Una petición desconocida, un ECID ausente o un búfer insuficiente
producen una respuesta de longitud cero. No se conoce una correspondencia
de este mensaje local con el protocolo de Apple.

En Windows pasaron las 13 pruebas de virtio_pci con j473-pcie. En la VM
de 8 GiB con una capa QCOW2 nueva, el firmware indicó
`STELA J473 isolated identity queue Ok(())`. Golden Gate llegó al escritorio.
IORegistry mostró pci106b,1a0c con 4096 bytes asignados y sin transporte
VirtIO asociado. No se observó tráfico de identidad del invitado.

En el IPSW UniversalMac 27.2.1 26B131, BuildManifest.plist asigna
kernelcache.release.mac14g a j473ap y kernelcache.release.vma2 a
vma2macosap. Al enumerar LC_FILESET_ENTRY, mac14g tenía 349 entradas y
carecía de com.apple.driver.AppleVirtIO y com.apple.driver.AppleVirtualPlatform.
Ambos paquetes figuraban entre las 216 entradas de vma2. Los UUID de
`sysctl kern.uuid` y de AppleT8112PCIe en `kmutil showloaded` coincidieron
con los de mac14g. Los dos paquetes ausentes tampoco aparecían cargados
en la VM, aunque sus manifiestos estaban en /System/Library/Extensions.

El 28 de diciembre, entre las 17:21:45 y las 17:23:57 del invitado,
las diez últimas líneas ADIProvisioningEnd de akd y adid en la consulta
de ocho minutos incluían -43004. Son líneas de registro, no un recuento
de intentos de inicio de sesión. No se atribuye el fallo a una condición
de certificación ni a la falta del transporte solo por esta coincidencia.

### VMA2 y PCI directo en Golden Gate (imagen 12)

El BuildManifest de 26B131 describe vma2macosap con chip 0xFE00 y placa
0x20. Su árbol declara VirtualMac2,1 y AppleVirtualPlatformARM, 32 nodos
de CPU antes de la preparación, PSCI y un GICv3. No contiene el puerto
apcie, los DART PCIe o el AIC de J473DEV. El [controlador VMA2](src/virtio_pci/bridge/vma2.rs)
valida el árbol y traduce las direcciones de arm-io a direcciones físicas.
Se contrastaron ECAM y el distribuidor con el
[modelo VMApple de QEMU](https://github.com/qemu/qemu/blob/master/hw/vmapple/vmapple.c).
La longitud de la ventana PCI se toma del árbol local de 26B131.

| Recurso | Base física | Tamaño |
|---|---:|---:|
| Distribuidor GIC | 0x10000000 | 0x10000 |
| Redistribuidores GIC | 0x10010000 | 0x400000 |
| Marco MSI | 0x1fff0000 | 0x10000 |
| ECAM | 0x40000000 | 0x10000000 |
| Memoria PCI | 0x50000000 | 0x2fff0000 |

Para repetir la prueba, extraer el contenido dtre descomprimido de
`Firmware/all_flash/DeviceTree.vma2macosap.im4p` del IPSW local. En esta
compilación el ADT ocupa 61212 bytes. Guardarlo en `EFI/stela/vma2.adt`
del medio de ensayo, sin cambiar la ruta de arranque del sistema instalado.
Asignar a `STELA_TEST_VMA2_ADT` la ruta local del ADT para que las pruebas
usen también el árbol real además del sintético.

```sh
cargo test --locked --release -p stela-soc --lib virtio_pci --features j473-pcie,vma2-pcie
cargo build --locked --release --manifest-path crates/stela-boot/Cargo.toml --target x86_64-unknown-uefi --features hosted-reims-graphics,j473-pcie,vma2-probe
```

Pasaron 16 pruebas. En la VM de 8 GiB, UEFI informó
`STELA VMA2 isolated ECAM=0x40000000 GICD=0x10000000 PCI+VirtIO+INTx Ok(())`.
La autoprueba enumera una función en 00:00.0, asigna BAR0, programa la
cola mediante accesos de 64 bits, comprueba la respuesta local y observa
la activación y retirada de INTA (INTID 64) en la salida del dispositivo.
Solo usa un bus y RAM privados. No entrega la interrupción a una CPU.

El lector de placas físicas `stela_soc_data::board::board` rechazó ese
ADT original por falta de `/product/product-soc-name`. Su tipo Board
también presupone UART Samsung, watchdog y AIC. Hace falta una ruta
de arranque para el conjunto VMA2 que conecte GICv3, PSCI, PL011,
almacenamiento virtual y la selección del núcleo correspondiente.
El arranque posterior a la autoprueba sigue siendo J473DEV con mac14g.
La imagen no sustituye el núcleo ni la identidad instalada.

En el escritorio, `sysctl hw.model kern.uuid` confirmó Mac14,3 y el mismo
UUID de mac14g. IORegistry contó cero instancias de AppleVirtIOTransport.
La consulta de akd con `log show --last boot --info` encontró siete líneas
ADIProvisioningEnd con -43004, de 17:45:12 a 17:45:44 el 28 de diciembre.
No se introdujeron credenciales del App Store. El resultado corresponde
a J473DEV y deja pendiente la comprobación bajo un núcleo VMA2.

### Comparación de las entradas de arranque de 26B131

El [ejemplo de inventario](../stela-loader/examples/vma2_inventory.rs)
lee el IPSW local sin extraer archivos a disco. Desde la raíz de Stambha
se ejecuta con el siguiente comando.

```sh
cargo run --locked --offline -p stela-loader --example vma2_inventory -- UniversalMac_27.2.1_26B131_Restore.ipsw
```

Selecciona la variante Customer Erase Install (IPSW) de cada placa.
RestoreBehavior por sí solo resulta ambiguo porque macOS Customer también
declara Erase. El programa comprueba los SHA-384 de DeviceTree, KernelCache
y StaticTrustCache contra el manifiesto incluido y decodifica esos tres
componentes. Esa comprobación de consistencia no autentica el IPSW.
Para OS, SystemVolume, RestoreRamDisk y BaseSystem solo compara las rutas
y los digest declarados, que coinciden entre ambos perfiles en 26B131.

| Observación del cargador | j473ap | vma2macosap |
|---|---:|---:|
| Chip y placa | 0x8112 / 0x24 | 0xfe00 / 0x20 |
| Imagen del núcleo construida en memoria, bytes | 125337600 | 81674240 |
| Segmento ejecutable de entrada | `__TEXT_BOOT_EXEC` | `__TEXT_EXEC` |
| Entradas de StaticTrustCache | 18480 | 18480 |
| Componentes SPTM y TXM de instalación y restauración | Presentes | Ausentes |
| Base de RAM devuelta por board_dram_base | 0x800000000 | Perfil ausente |

El constructor de [boot prepare](../stela-cli/src/boot.rs) pide los dos
monitores y [el arranque instalado](../stela-loader/src/installed.rs)
busca los objetos sptm y trxm. El [diseño del paquete](../stela-loader/src/boot_bundle/layout.rs)
inicia la ejecución en SPTM. VMA2 necesita su propia ruta de preparación
y entrega del control antes de que intervenga el controlador PCI. El
inventario construye imágenes de memoria sin ejecutarlas y mantiene
intactos los requisitos de las placas físicas.

El árbol VMA2 del IPSW deja /memory/reg a cero. La ventana PCI traducida
es [0x50000000, 0x7fff0000). El [modelo de QEMU](https://github.com/qemu/qemu/blob/master/hw/vmapple/vmapple.c)
inicia RAM en 0x70000000 y usa una ventana PCI menor. Combinar esa base
con la ventana original de 26B131 solaparía 268369920 bytes con 8 GiB
de RAM. Es una incompatibilidad entre dos mapas hipotéticamente combinados.
La ruta experimental sitúa la RAM en 0x80000000, al final de arm-io.
Queda por confirmar la base que usaría el firmware de Apple.

## Ensayo de arranque VMA2 en Stambha

El inventario permite generar una imagen de ejecución con un segundo argumento.
Usa una ruta de salida nueva y comprueba los componentes frente al manifiesto
del IPSW. Esa comprobación local no certifica el arranque ante Apple.

```text
cargo run --locked -p stela-loader --example vma2_inventory -- <IPSW> <source.bin>
cargo test --locked -p stela-soc --features vma2-pcie,j473-pcie --lib
```

Compilar stela-boot para x86_64-unknown-uefi con la opción `vma2-boot`.
En un medio de pruebas colocar `source.bin` junto a `EFI/stela/stela.cfg`.
Usar `--system --storage <destino>` y los cuatro parámetros impresos por
`VMA2 raw`. Para la primera prueba se añadió `--budget 30000000` y se
aislaron las escrituras en una capa qcow2 nueva. La opción `vma2-probe`
sigue siendo un ensayo independiente de preparación en memoria.

La imagen de ejecución describe un procesador y 8 GiB. La placa utiliza
el distribuidor y los redistribuidores GICv3, las interfaces ICC de ambos grupos,
PSCI por HVC, salida PL011 y una cola de disco en el segundo dispositivo
PCI. El identificador y la variante del disco raíz siguen el
[modelo VMApple de QEMU](https://github.com/qemu/qemu/blob/master/hw/vmapple/virtio-blk.c).
El modelo de disco admite bloques de 512 o 4096 bytes y exige peticiones
alineadas con el tamaño del bloque físico. El disco auxiliar, la pantalla
virtual y la topología multinúcleo del invitado quedan pendientes.

Para 26B131, la RAM comienza en `0x80000000` y la colección se carga en
`0x81004000`. El desplazamiento respecto del comienzo de un bloque de
32 MiB coincide con el de la dirección virtual de enlace. El código de
arranque construye las primeras tablas con bloques de ese tamaño. Si se
carga directamente en la base de la RAM, el salto a direcciones virtuales
falla. El cargador retira las recetas de propiedades que han quedado sin
resolver antes de calcular la longitud del árbol que leerá XNU.

En la v24 XNU rechazó la caché de confianza por estar tras el kernel.
La v25 situó tanto el árbol como la caché antes del kernel. Falló la
lectura en `0xfffffe0006f8aae0`, cuatro bytes tras el inicio del árbol.
La v26 sitúa solo la caché en `0x80f94000` y el árbol tras la colección.
La [inicialización de memoria de XNU](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm64/arm_vm_init.c)
incluye el árbol en EXTRADATA únicamente si SecureDTIsLockedDown() lo indica.
El inventario compara el módulo de la caché con los bytes de la IPSW.

La [cabecera pública de XNU](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm64/hv_hvc.h)
da nombre a las llamadas de autenticación de punteros. En esta prueba
`SET_INITIAL_STATE` instala las cinco parejas generadas para este arranque.
La devolución de dos identificadores locales por `GET_DEFAULT_KEYS` en
x2 y x3 es una interpretación experimental del punto de llamada de 26B131.
Falta validar su uso posterior al cambiar de contexto. El motor conserva
las comprobaciones de autenticación. Estas claves son independientes del
SEP, de la identidad de la plataforma y de los servicios de Apple.

La línea `ENTRY` describe la entrada prevista. Comprobar además el contador
de instrucciones y el motivo de parada antes de atribuir progreso al kernel.
Para evaluar ADI hace falta llegar a los servicios de macOS y verificar el
modelo y los eventos del mismo arranque.

### Resultado de la prueba con 26B131

La v26 llegó a PL011 e informó de una instrucción sin implementar en
`0xfffffe000a7f7c54` (`msr ICC_BPR0_EL1, xzr`). La v27 añadió la ruta
FIQ del grupo 0 y separó el reconocimiento y el fin de interrupción de
ambos grupos. Queda pendiente la preempción anidada según BPR.

La v27 imprimió `Darwin Kernel Version 27.2.0` para RELEASE_ARM64_VMAPPLE
y `VM bootstrap done`. Las 516220 páginas libres y 8068 cableadas suman
524288 páginas de 16 KiB (8 GiB). El primer acceso sin dispositivo fue
una lectura en `0x30260000` desde `0xfffffe000a098f88`. El árbol de la
imagen identifica `avp-ctrr` con `reg = (0x20260000, 0x10000)` relativo
a arm-io en `0x10000000`. Tras otra excepción XNU informó de gPanicBase
sin inicializar. La ejecución terminó por el límite de 30 millones de
bloques. Hay que determinar el contrato de protección de memoria y
verificar su aplicación antes de aceptar ese dispositivo como operativo.
No se observó montaje del disco raíz ni ejecución de ADI en esta prueba.

### AVP CTRR y arranque de Golden Gate hasta AppleVirtualPlatform

La v28 instala el dispositivo en `0x30260000`. El modelo experimental
implementa la identificación, la versión y los controles usados por 26B131.
Solo el banco del kernel tiene una región asignada. El firmware la obtiene
de la caché de confianza y la colección, hasta el final de `__TEXT_EXEC`.
Rechaza segmentos modificables dentro del intervalo. Al bloquear el banco
en el desplazamiento `0xb0`, el motor aplica MemoryLocks y la ruta DMA
VirtIO rechaza escrituras solapadas. La prueba de placa verifica que
escribir cero tras el bloqueo no lo revierte.

La v29 agotó 600 millones de bloques en el cálculo de la posición del
indicador de progreso con altura cero. La v30 reservó una superficie de
1024 × 768 × 32 bits en RAM tras BootArgs y llegó a IONVRAM, que detectó
un banco de cero bytes. La v31 entrega un banco CHRP vacío de 64 KiB.
Es una instantánea de arranque sin persistencia y sin variables del huésped
J473. La superficie de arranque aún no se presenta en el visor.

En la v31, con un procesador, 8 GiB y disco temporal, XNU anunció
`CTRR (MMU) Begin: 0x80f94000 End: 0x84867fff, setting lockdown`.
Al detenerse, el motor confirmó `VMA2 avp-ctrr CPU lock=Some((80f94000, 84867fff))`.
La primera lectura sin dispositivo fue en `0x30010000` desde
`0xfffffe0008aa9774` en AppleVirtualPlatform. Según el
[mapa de QEMU](https://github.com/qemu/qemu/blob/master/hw/vmapple/vmapple.c)
y su [interfaz de disco](https://github.com/qemu/qemu/blob/master/hw/vmapple/bdif.c),
corresponde a BDIF, base `0x30000000`, dispositivo AUX `+0x10000`,
registro de estado `+0`. La prueba carecía de un disco auxiliar BDIF.
El kernel entró en pánico antes de llegar al App Store. No hay un resultado
de ADI para esta configuración.

### BDIF auxiliar en 26B131

Con la VM apagada, `python crates/stela-soc/vma2_aux.py system.raw prueba.qcow2 --img qemu-img`
crea una capa nueva sobre el disco Stambha de una partición. Añade 65536
sectores de 512 bytes en el espacio ampliado. Pasar la opción
`--vma2-aux STELAANS:<GUID>` impresa por el programa a stela.cfg y usar la
capa como disco de QEMU. El firmware sin esa opción conserva el mapa previo.
El disco principal sigue en VirtIO. BDIF solo atiende AUX en 0x30010000.

La capa conserva las escrituras mientras la base no cambie. Antes de
volver a usar el disco original por separado, exportar AUX con la VM
apagada. Usar el primer sector impreso multiplicado por 512 como OFFSET.

```
qemu-img convert --image-opts -O raw "driver=raw,offset=OFFSET,size=33554432,file.driver=qcow2,file.file.driver=file,file.file.filename=prueba.qcow2" bdif.raw
```

Para otra prueba sobre la base actualizada, crear una capa nueva con
`--aux bdif.raw` y actualizar el GUID en stela.cfg. No reutilizar capas
antiguas con una base modificada. La copia inicial está vacía y no
contiene un sistema de archivos ni material de aprovisionamiento.

La v33 confirmó el bloqueo CTRR, una consulta de registros BDIF y cero
transferencias BDIF. AppleCredentialManager comunicó AVP=YES y USESEP=NO.
AppleVirtualPlatform provocó una excepción en 0xfffffe0008ab58a8 al
escribir en 0x4ffff8, fuera de la ventana AUX. No se llegó a ADI.
La persistencia se comprobó aparte mediante escritura, cierre y reapertura
de un archivo desde el controlador y mediante importación y exportación
de 32 MiB sintéticos en una capa qcow2 desechable.

### Configuración DMA de AppleVirtualPlatform en 26B131

En la colección local, la escritura en `0x4ffff8` corresponde a
`AppleVirtualPlatformDma::performDmaNoAlloc`. La llamada desde
`AppleVirtualPlatformARMPE::readDMAConfigRegister` entrega por MMIO
una dirección física de 64 bits. El modelo experimental lee un descriptor
de 24 bytes en orden little-endian. Los campos son versión (u16), dirección
de transferencia (u8), finalización (u8), selector (u32), dirección del
búfer (u64) y capacidad (u64). Al responder, sustituye los dos últimos
campos por estado y longitud y escribe la finalización en último lugar.
Las escrituras pasan por la misma protección CTRR que BDIF y VirtIO.

La v34 registró una lectura de versión 1, selector 1, con 4096 bytes de
capacidad. El constructor de la placa puede aportar el dato mediante
`set_vma2_config_one`. Se desconoce el contenido que espera el invitado.
Sin dato configurado, la respuesta experimental fue ENOENT (2), con cero
fallos de descriptor. XNU continuó hasta una lectura en `0x4006cc`.

La v35 expone allí 32 bytes de solo lectura para
`AppleVirtualPlatformHostInfo::hostHardwarePlatform`. Con el mismo EFI
y una parada de diagnóstico en `0xfffffe0008ab832c` (v36), el contador
de lecturas fue 8 y el búfer invitado contenía `Stambha-x86_64`.
Sin esa parada, la v35 terminó en AppleS8000AES al leer `0x30230000`
desde `0xfffffe00086ff3fc`. El controlador anunció dos regiones de
0x4000 bytes en `0x30220000` y `0x30230000`. No hubo prueba de ADI.

### AppleS8000AES en VMA2, 26B131

La v37 reutiliza el motor AES existente con dos regiones de 16 KiB en
`0x30220000` y `0x30230000`. El árbol de Golden Gate contiene
`aes,s8000`, versión 3, y la pareja de interrupción (50, 1) del GIC.
El modelo usa 36 bits para las direcciones. El DMA físico pasa por la
protección CTRR y el GIC recibe el nivel de la línea 50 incluso al
reconocer una interrupción sin añadir comandos a la cola. Las claves
de hardware permanecen deshabilitadas. La prueba
`vma2_aes_software_key_dma_ctrr_and_gic` verifica un bloque AES-128
con clave de software, la interrupción de fin de comando, su retirada
y el rechazo de una escritura en la zona del kernel.

En tres arranques con el mismo EFI, AppleS8000AES anunció ambas regiones,
versión 3 y ancho 36. No se repitió el fallo en `0x30230000`. La v37
se detuvo en AppleParavirtIOSurface al leer `0x30211028`. Dos arranques
con un punto de parada en el retorno de AppleS8000AESAccelerator::start
(`0xfffffe00086fcbb8`, medio v38) fallaron antes de alcanzarlo, uno al
escribir en `0x20050010` (PL031) y otro al leer `0x30240018` (avp-rtc).
El orden de inicio varía. No quedaron confirmados el retorno del
controlador, una transferencia AES iniciada por macOS ni el resultado de ADI.

### VMA2, relojes e inicio de IOSurface (26B131, v39 y v40)

PL031 y AVP RTC usan el mismo instante UTC del firmware y el contador de
24 MHz. La carga de PL031 afecta solo a ese reloj. Se modelan su alarma
y la línea 34 del GIC. AVP entrega microsegundos y conserva el control y
la máscara. No genera eventos de suspensión ni de ajuste del anfitrión.
Sigue apareciendo `Failed to read AvpRtc NVRAM variable` en algunos arranques.

El mapper de IOSurface en `0x30210000` anuncia el formato básico y acepta
la configuración inicial de la tabla y la cola. Aún falta el servicio
gráfico que conecta las superficies con el anfitrión. Las solicitudes
de trabajo se rechazan sin avanzar el índice de finalización.

En tres arranques v39, el primer acceso sin dispositivo fue la escritura
de 0x40 en `0x2006040c`. La v40 incorpora PL061 con botones en reposo.
Sobre la misma capa temporal con 8 GiB de RAM invitada se observó lo siguiente.

| Arranque v40 | PL031 | AVP RTC | IOSurface | Primera parada |
|---|---:|---:|---:|---|
| 1 | 0 | 0 | 6 | AppleParavirtGPUIOGPUFamily lee `0x30201018` en `0xfffffe00086b1750` |
| 2 | 3 | 5 | 0 | AppleVirtualPlatformPCIEMSIController.cpp, línea 64 |
| 3 | 3 | 0 | 0 | Misma aserción MSI en `0xfffffe0008ab8738` |

Las cifras cuentan accesos MMIO. El orden de inicio varía y no se
confirmó la inicialización de los tres en una misma ejecución. Revisar
el registro de tipo del marco MSI (`type & kTypeRegisterValidMask`) y
el dispositivo APV_GFX. Ningún arranque llegó a ADIProvisioningEnd.
La comparación de AUX con la copia previa dio contenido idéntico.

### VMA2, MSI, detección gráfica y disco raíz (26B131, v41 a v45)

El marco MSI publica el bit válido, SPI inicial 96 y 32 vectores. La prueba
local comprueba ambos extremos, reconocimiento y fin de interrupción.
APV_GFX permite el sondeo de 32 bits y la desactivación del controlador.
La versión cero indica que no hay procesador de comandos PVG disponible.
Faltan renderizado, mapeo de superficies en el anfitrión e interrupciones
gráficas. El transporte VirtIO del disco sigue usando INTx.

La v41 llegó a esperar un medio Apple_HFS. Para reproducir la v42 se
añadió `rd=uuid boot-uuid=<grupo del volumen instalado>` a los argumentos
de la copia temporal. Desde la v43 también se rellenó en la copia la
propiedad vacía `/chosen/apfs-preboot-uuid` con el mismo UUID y un NUL
(37 bytes). El EFI no contiene identificadores específicos de la VM.
En v42 hubo un rechazo DMA. Con v43 y v44 el disco completó nueve
lecturas, sin que se publicara el volumen raíz.

La v45 anuncia VIRTIO_BLK_F_BLK_SIZE y verifica las cabeceras GPT de
4 KiB dentro de la partición de 512 bytes. La capacidad termina en la
cabecera secundaria y las solicitudes siguen contando sectores de 512.
En dos arranques independientes con la misma capa temporal se registraron
745 servicios y 745 finalizaciones, una lectura del tipo MSI, cero mensajes
MSI y la secuencia de GPU de dos lecturas, propuesta y consulta de versión.
AppleFileSystemDriver publicó Macintosh HD como disk3s1 en ambos.

APFS no encontró el hash raíz y el manifiesto reenviados por el cargador
ni `root-snapshot-name`. Ambos arranques terminaron en
`apfs_vfsops.c:2921` al seleccionar la instantánea, antes de ADI.
Revisar la entrega de los metadatos auténticos de Preboot por la ruta
VMA2 en comparación con `stela-loader/src/boot_bundle.rs`. El fallo no
demuestra que el volumen original tenga el sello dañado.

### VMA2, Preboot y raíz sellada (26B131, v46 a v51)

Con la VM apagada, generar el fichero de ejecución desde el IPSW de la
misma compilación y el disco instalado de Reims. El tercer argumento
opcional es el disco RAW exterior, abierto en modo de solo lectura.

```text
cargo run --locked -p stela-loader --example vma2_inventory -- <IPSW> <nuevo-source.bin> <system.raw>
```

Usar las direcciones emitidas y una capa de escritura con AUX sobre el
mismo disco. Regenerar la imagen si cambia el sistema instalado. La
selección requiere un único contenedor con volumen System. Se leen el
grupo, la ruta de objetos, el manifiesto y los registros isys y csys de
Preboot. Se cotejan los digest con el manifiesto y se exige el sello de
la instantánea nombrada. Estas comprobaciones locales no certifican la
firma de Apple. Sin el tercer argumento se conserva la prueba sin disco.

La v48 montó la instantánea 524 y se detuvo en apfs_vfsops.c:2007 al
faltar el registro de BaseSystem. Con ambos registros, la v49 y la v50
validaron los hashes de disk3s1 y disk5s1 con ARV activo. vfs_switch_root
terminó con error 0 y se activó el intercambio. La v51 produjo una
imagen idéntica a la v50 tras separar la prueba de argumentos.

El ensayo prolongado y el de la UEFI recompilada agotaron su presupuesto
tras repetir el bloque de 0xfffffe0009ed45e8. La secuencia de HVC y
espera coincide con SET_ROP_KEY_REGISTERS en
[pac_asm.h](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm64/pac_asm.h).
El servicio VMAPPLE_PAC_SET_B_KEYS (0xc1000003) aún recibe la respuesta
de función no admitida. Falta comprobar el cambio de contexto PAC en la
CPU virtual. No se alcanzó el escritorio ni se ejecutó ADI.

### VMA2, cambio de contexto PAC (26B131, v52 a v54)

La [interfaz de XNU](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm64/hv_hvc.h)
asigna 0xc1000003 a `SET_B_KEYS` y 0xc1000004 a `SET_EL0_DIVERSIFIER`.
El motor acepta las dos llamadas por HVC 0 en EL2 con un banco virtual
inicializado. El selector llega en x1. Se interpreta el par de selectores
iniciales de x2 y x3 como ROP y JOP, respectivamente, según
[vmapple_pac_get_default_keys](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm/machine_routines_apple.c#L201-L222).

Stambha utiliza HMAC-SHA-256 con una semilla privada nueva por arranque.
La derivación distingue instrucción y datos, A y B, usuario y kernel.
El selector ROP cambia las dos parejas B. El diversificador de EL0 cambia
las cuatro parejas de usuario y conserva las del kernel. APGA permanece
independiente. Cada CPU conserva su contexto y comparte la semilla del
arranque para que una tarea pueda migrar. Los selectores y las claves
quedan fuera del registro de diagnóstico.

El intérprete y el traductor seleccionan el mismo banco. Al cruzar entre
EL0 y EL2 con bancos separados, el motor vuelve a enlazar las direcciones
de las claves. Las transiciones nativas que solo actualizan etiquetas
no bastan para cambiar esas direcciones.

En v52 y v53 se invirtieron los selectores y apareció una excepción
al intentar cargar launchd. Con el orden corregido, dos ensayos v54
superaron ese punto y se detuvieron tras 818 lecturas del anfitrión.
El registro indicó un rechazo de la cola DMA sin detallar el motivo.

### VMA2, lecturas de arranque de launchd (26B131, v55)

Se amplió el límite de la cadena de disco de 128 KiB a 1 MiB más
16 bytes para la cabecera. Las otras funciones conservan el límite
de 4 KiB y siguen vigentes las comprobaciones de acceso DMA. La cola
informa de errores de tamaño y solapamiento sin registrar los datos.
La prueba de disco cubre una lectura de 1 MiB y el rechazo de una
solicitud de 1 MiB más 4 KiB.

Con la misma capa temporal, la v55 alcanzó 964 lecturas y dyld del PID 1
confirmó el mapeo de la caché compartida. Después se repitió el bloque
0xfffffe0009ed5144 al solicitar 0xc1000005. La v54 no registraba el
tamaño de la solicitud fallida, por lo que su tamaño exacto se desconoce.

### VMA2, uso temporal de claves de usuario (26B131, v56)

La pareja [ml_enable_user_jop_key y ml_disable_user_jop_key](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/arm64/machine_routines_asm.s)
usa `VMAPPLE_PAC_SET_EL0_DIVERSIFIER_AT_EL1` con el modo en x1 y el
selector en x2. En la ejecución VHE, la llamada desde EL2 prepara un
banco temporal para operaciones privilegiadas con la diversificación
solicitada. El modo 0 restaura las direcciones y los valores del banco
del kernel. El banco permanente del proceso no cambia.

La prueba del motor pasa por las cuatro llamadas de inicialización,
consulta y cambio de selectores, y después activa y desactiva el banco
temporal con dos selectores distintos. También comprueba la restauración
de los punteros que utiliza el traductor. En Windows se ejecutó en una
copia de pruebas sin los módulos exclusivos de Unix.

Dos arranques de la misma UEFI con el disco de Golden Gate, el segundo
en una capa recién creada, superaron las esperas PAC. En ambos se
mapearon las bibliotecas de dyld y launchd informó de mount-phase-1,
data-protection, detect-installed-roots y select-boot-mode. El último
paso registrado fue select-boot-mode. El segundo ensayo acumuló al menos
120 s sin salida del invitado. El número de lecturas se mantuvo en 2259.
No se reprodujeron el rechazo DMA ni el fallo de instrucción. No hay
evidencia suficiente para atribuir la espera a las cookies de Preboot
o al aviso de almacenamiento borrable. El perfil VMA2 de diagnóstico
continúa sin escritorio y no se probó ADIProvisioningEnd.

### Espera durante `select-boot-mode` en Golden Gate

En el control J473DEV (201) también aparecen el aviso de cookie y los
cuatro mensajes de almacenamiento borrable. Entre `select-boot-mode` y
`commit-boot-mode` pasan 31,5 ms. En VMA2 (52, 56 y 57) se repiten dos
pilas suspendidas. Para identificarlas desde la raíz del repositorio,
usar la imagen de arranque sin desplazamiento que generó el registro.

```powershell
python crates/stela-soc/vma2_waits.py target/vma2-boot51.bin target/vma2-v57/serial.log
```

La herramienta muestra los símbolos precedentes cercanos en tres
módulos del fileset. Son aproximaciones y omiten marcos intermedios.
El número de muestra agrupa las esperas simultáneas. La edad mide
la suspensión de cada hilo, no la duración de la tarea de launchd.

* APFS pasa de `_load_wrapping_key` a `_wrapping_key_get`. AppleVPKeyStore
  llega a `__ipc_unwrap_media_key_v1` y `local_deliver_msg`.
* Otro hilo de AppleVPKeyStore pasa por `_xart_blob_read_uuid`,
  `_xart_locker_get_size` y `_xart_locker_call`. AppleVirtualPlatformXART
  llega a `load` y `ean`. Esta espera empieza unos seis segundos antes.

En la quinta muestra del ensayo 57 las edades fueron 290 y 296 s,
respectivamente. Tras más de cinco minutos seguían registradas 2258
lecturas del anfitrión y launchd no había anunciado `commit-boot-mode`.

El volumen APFS xART ya se montó. El controlador de plataforma también
busca el servicio AppleNVMeEAN, incluido en AppleVirtIOStorage junto a
AppleVirtIOUtilStorageDevice. El registro solo muestra `fDeviceRole 1`.
El puente de Stambha ofrece una función de almacenamiento en el slot 1
y reserva AUX para BDIF. En QEMU el [tipo de disco VMApple](https://github.com/qemu/qemu/blob/master/hw/vmapple/virtio-blk.c)
ocupa el campo `max_secure_erase_sectors`. La [enumeración](https://github.com/qemu/qemu/blob/master/qapi/virtio.json)
asigna 1 a raíz y 2 a AUX.

### Segundo disco VirtIO y registro de EAN

Desde el ensayo 58, `--vma2-aux` publica la partición de 32 MiB en
BDIF y en PCI 00:02.0 (rol 2, INTID 66). Dos ventanas de `Shared`
acceden a los mismos sectores. El disco raíz conserva su geometría
y su interrupción. Sin AUX, el slot 2 permanece vacío.

La prueba `vma2_aux_shares_sectors_and_has_independent_irq` comprueba
el acceso en ambas direcciones entre la cola VirtIO y el backend de
BDIF. La prueba `bdif_round_trip_and_refusals` cubre el DMA de BDIF.
El transporte procesa la barrera VMApple 0x10000 en orden y vacía la
caché si el dispositivo la anuncia. Los contadores de solicitudes no
recogen los datos transferidos.

Golden Gate enumeró `fDeviceRole 1` y `fDeviceRole 2`, creó siete
regiones de utilidad y anunció `EAN Registration done`. En el ensayo
58, con una imagen AUX de ceros, apareció `EAN is not formatted = 0`,
seguido de `No AppleVirtualPlatformXART content in EAN` y varios
`eanWrite proposed (e00002bc)`. El kernel se detuvo durante
`data-protection` con `M key derive-from-D failed` en
`operations_xart.c:2569`. Es anterior a `select-boot-mode`.
El registro del servicio no implica que EAN esté inicializado.

El ensayo 59 enumeró primero el rol 2, registró un rechazo de cola DMA
sin identificar la función y solo anunció dos regiones. No apareció
`EAN Registration done` y la última tarea fue `select-boot-mode`.
No se ha demostrado una relación causal con el orden de enumeración.

En el ensayo 60 con el mismo firmware que 59, EAN volvió a registrarse.
VirtIO AUX completó dos lecturas y una escritura sin errores. Tras cerrar
QEMU, dos páginas de 4096 bytes de AUX tenían contenido distinto de cero
(índices 2560 y 2564). Al arrancar otra vez sobre la misma capa se
repitieron los contadores y el fallo de xART en `data-protection`.
No se puede asociar la escritura completada con `eanWrite proposed`
solo por los contadores. Quedan por comprobar el formato de la región
EAN y el origen del rechazo intermitente de cola. Ninguna ejecución
alcanzó `commit-boot-mode` ni permitió probar ADI.

### EAN vacío en Golden Gate 26B131

En la tabla `util` de esta imagen VMA2, la región 6 ocupa los últimos
6 MiB de AUX desde el desplazamiento de 26 MiB. Las dos páginas que
cambiaron en el ensayo 60 pertenecían a la región 2. Para una capa nueva
con EAN vacío, añadir `--init-ean` a la invocación de `vma2_aux.py`.
El script rechaza una región con cualquier byte ocupado. Para reutilizar
un AUX ya inicializado usar solo `--aux`. El archivo de entrada queda
intacto. La cabecera de 4096 bytes contiene versión 1, firma 0xeaeaeaea,
cero entradas, capacidad en bytes, primer byte libre y CRC32 al final.
El resto del contenido lo genera el invitado.

En el primer arranque 61 el controlador registró EAN y completó 20
lecturas y 18 escrituras AUX sin errores. Tras cerrar QEMU, el recuento
era 2, el primer byte libre 12288 y el CRC32 válido. Al arrancar otra vez
la misma capa, AppleVPKeyStore cargó los 581 bytes de estado guardados
en el arranque anterior. Hubo 5 lecturas y 1 escritura sin errores.
Desapareció el fallo de `eanWrite proposed`. Ambos arranques llegaron a
`select-boot-mode` pero AppleVPKeyStore indicó `no D-key present` y el
kernel se detuvo en `operations_xart.c:2569`. La persistencia del estado
no confirma que se haya completado la inicialización de la instalación.
Para el siguiente ensayo hay que contrastar la preparación del disco
y su AUX durante una instalación VMA2 con el uso de una instalación
procedente de J473DEV. No copiar material de claves entre plataformas.

El transporte excluye del cálculo de solapamiento las dos palabras
opcionales de evento cuando no se ofrece EVENT_IDX. El ensayo unitario
de AUX coloca el anillo usado justo después del disponible. Los errores
DMA distinguen alineación, solapamiento, exceso de entradas y descriptores
inválidos. El aviso genérico del ensayo 59 no identifica cuál ocurrió.
En un tercer arranque sobre la misma capa se recuperó el estado, pero
el mismo fallo se produjo durante `data-protection`. En ninguno de los
tres se reprodujo el rechazo de cola ni se llegó a `commit-boot-mode`.

### Arranque independiente del entorno de recuperación VMA2

Para comprobar la inicialización de una instalación VMA2 desde su propio
entorno de recuperación, el ejemplo admite una salida adicional.

```powershell
cargo run --offline --locked --target-dir target/auth-host -p stela-loader --example vma2_inventory -- $ipsw target/vma2-recovery.bin --restore-probe
```

Solo acepta una ruta de salida nueva. Usa el árbol, la colección de kernel,
la caché de confianza y el RAMDisk de la misma identidad VMA2 del IPSW.
Comprueba también los hashes de los miembros compartidos bajo sus dos
etiquetas. Estas comprobaciones son de coherencia del archivo local.
El cargador valida el mapa y el contenido del RAMDisk antes de escribir.
La salida instalada normal de 26B131 siguió siendo idéntica byte a byte.

Para esta prueba compilar el firmware con `vma2-restore` en lugar de
`vma2-boot`. El ensayo 62 excedió el límite inicial de 384 MiB al leer
la imagen de 458276864 bytes. La variante usa 704 MiB de memoria inicial
y conserva el límite de 1/16 de la memoria libre del firmware. El ensayo
63 usó 15100 MiB de QEMU, 2 GiB de RAM baja y 8 GiB visibles para XNU.
Usar las direcciones emitidas por el ejemplo, una capa desechable con
`--init-ean` y la red desconectada. Nunca apuntar al disco base para
escritura. No enviar órdenes de instalación o borrado en esta prueba.

Golden Gate arrancó desde `md0`, completó el arranque temprano de launchd
y ejecutó `com.apple.restored_external` (PID 5). El arranque de recuperación
no incluye la misma selección de modo que el sistema instalado. La tarea
`commit-boot-mode` en este registro no demuestra que arranque el escritorio.
El ensayo 63 registró `RingOverlap`, 435 solicitudes completadas en el
disco raíz y cero en AUX. La ejecución terminó por presupuesto de bloques.

El ensayo 64 llegó a `restored_external` con EAN registrado y completó
8 lecturas y 6 escrituras AUX sin errores. A continuación se usó la imagen
normal de arranque con la misma capa sin reinicializar AUX. Durante el
arranque normal se completaron 17 lecturas y 13 escrituras AUX. Volvió a
aparecer `no D-key present` y el kernel se detuvo en `select-boot-mode`.
Arrancar en recuperación por sí solo no aprovisionó el sistema instalado.
No se ejecutó una restauración ni se probaron servicios de cuenta.

### Persistencia de NVRAM en la región de utilidad 2

En 26B131, la región 2 comienza a 10 MiB de AUX. El firmware lee los
dos bancos CHRP de 64 KiB anunciados al invitado antes de iniciar XNU.
Valida las sumas de comprobación y copia el banco válido de mayor
generación y su índice a las propiedades reservadas en el árbol. Si
ambos están a cero conserva el banco inicial. Si hay datos pero ningún
banco válido, detiene el arranque sin escribir en AUX.

En el ensayo 67, después del arranque del RAMDisk de recuperación,
el sistema instalado recibió el banco 0 de generación 2. Al reiniciar
la misma capa recibió la generación 4. Persistió el aviso de AvpRtc
y el fallo de AppleVPKeyStore por ausencia de la clave D. La entrega
de NVRAM por sí sola no resolvió el arranque.

### Solapamiento de los anillos en AUX

En el ensayo 68 la cola de AUX se configuró con 64 entradas. El anillo
disponible comenzaba a 1024 bytes de los descriptores y el usado a 1040.
Solo había 16 bytes entre ambos, frente a los 132 necesarios para el
disponible. El motor rechazó correctamente la transferencia antes de
acceder al disco. El disco raíz completó sus 435 solicitudes.

Desde el ensayo 69, AUX anuncia cuatro entradas antes de negociar la cola.
El anillo disponible ocupa 12 bytes. El límite se conserva tras reiniciar
el dispositivo y el disco raíz sigue ofreciendo 64 entradas. La prueba
`vma2_aux_shares_sectors_and_has_independent_irq` usa las distancias
medidas y comprueba la lectura y la escritura en ambas direcciones.
El arranque de recuperación completó 14 operaciones AUX, registró EAN y
lanzó `restored_external`. Al arrancar el sistema instalado sobre esa
misma capa se completaron 30 operaciones de AUX sin errores y persistió
el fallo de la clave D. Esta medida no explica por qué el controlador
eligió esa disposición en algunos arranques.

El ensayo 70 arrancó directamente la instalación con EAN recién
inicializado. AUX completó 20 lecturas y 18 escrituras sin errores y
se llegó a `select-boot-mode`, donde volvió a faltar la clave D. Ninguna
de estas tres ejecuciones reprodujo el rechazo de la cola.

El siguiente contraste es el transporte del entorno de recuperación.
En la colección 26B131, la personalidad AppleVirtIOUSBPCITransport
indica 106b:1a01 y 106b:1a04. AppleVirtIOUSBConfiguration requiere
106b:1a01 y proporciona el servicio de AppleVirtIOUSBDeviceController.
Que `restored_external` esté en ejecución no demuestra que pueda
intercambiar datos con el host ni que se haya realizado la instalación
inicial de VMA2.

### Enumeración de USB en recuperación

La variante `vma2-restore` publica 106b:1a01 en 00:03.0. El modelo
mantiene la configuración de dos colas, el recuento de avisos y el
reinicio del dispositivo. Todavía no hay un host conectado al otro
extremo. No consume los descriptores ni genera respuestas sin un evento
del host. No conecta dispositivos USB físicos.

El ensayo 71 detectó `AppleVirtIOUSBDeviceController`. Los presupuestos
de 225 y 525 millones de bloques terminaron antes de iniciar la pila USB.
Con un presupuesto de 1650 millones, el invitado registró AppleUSBMux,
encendió el controlador y esperó 120 segundos al host de restauración.
Tras agotar la espera, solicitó reinicio por PSCI. No se envió ninguna
orden de restauración. El registro final tras el reinicio del controlador
no permite deducir si las colas estuvieron activas durante la espera.

El ensayo largo 71 reprodujo la separación de 16 bytes en la cola de
64 entradas del disco raíz (1 servicio, 0 completados). AUX completó
11 operaciones. En el ensayo 72 se limitó también el disco raíz a cuatro
entradas y completó sus 435 operaciones. La recuperación llegó de nuevo
a la espera del host. Antes de reiniciar el controlador, el estado USB
era 15 (DRIVER_OK), con ambas colas habilitadas pero sin avisos del
invitado. Desde el ensayo 73 se contabilizan las activaciones y avisos
de toda la ejecución incluso después de un reinicio de la función.
Falta implementar el extremo host del enlace virtual y comprobar los
intercambios USB. El estado DRIVER_OK por sí solo no demuestra tráfico.

### Tamaño de la cola raíz

El límite de cuatro entradas funcionó en recuperación pero no en el
sistema instalado. En los ensayos 73 y 74, con y sin SEG_MAX, la lectura
de BaseSystem se interrumpió con error 12 después de 784 operaciones.
El firmware 75 reserva 256 entradas para raíz (tabla de 4096 bytes) y
cuatro para AUX. Las demás funciones conservan el valor inicial de 64.
Se mantienen las comprobaciones de solapamiento y el máximo de 1 MiB
por transferencia. En dos arranques de la misma capa el disco raíz
completó 2256 y 2257 peticiones. No se repitió el error de montaje.
Uno alcanzó `select-boot-mode` y los dos terminaron por la ausencia de
la clave D. No está demostrado que la nueva disposición elimine todos
los rechazos intermitentes.

El ensayo 76 de recuperación con el mismo firmware terminó por
presupuesto durante la espera del host. Completó las 435 peticiones
raíz y 16 de AUX. El controlador USB alcanzó DRIVER_OK una vez, con
ambas colas habilitadas y cero avisos. La próxima prueba de transporte
debe distinguir una cola vacía de una con búferes publicados antes de
DRIVER_OK. No asumir que cada publicación tiene un aviso asociado.

### Búferes de recepción USB sin aviso

El ensayo 77 sondeó los metadatos de ambas colas con bus mastering
habilitado. En recuperación y en el arranque normal se observó lo mismo
sin avisos ni errores de sondeo. Cada cola tenía 64 entradas. La cola 0
tenía cuatro cadenas pendientes y el primer descriptor permitía escribir
131072 bytes, sin continuación. La cola 1 estaba vacía. La medición
conserva la última muestra válida hasta la siguiente activación. No
lee el contenido de los búferes ni avanza el índice de completados.

Recuperación esperó al host y completó 435 operaciones raíz y 16 AUX.
Sobre la misma capa de prueba con 8 GiB, el sistema instalado recibió
NVRAM de generación 4 y completó 2257 operaciones raíz y 30 AUX.
AppleVPKeyStore volvió a indicar `no D-key present` antes del pánico
en `operations_xart.c:2569`. Para implementar el transporte falta
identificar el formato del primer evento del host para la cola 0.
La capacidad del descriptor no determina el tamaño de ese mensaje.
No se ha demostrado una relación entre el transporte USB y el pánico.

### Cuatro bancos USB y registros de control

El ensayo 78 expone clase PCI 0x0c03fe, cuatro colas y dos palabras
de control en BAR0 + 0x400 y + 0x404 según la
[investigación de vphone, sección 5.2](https://lakr233.github.io/vphone-cli/research/Host/hypervisor_paravirt_accelerators_and_usb.html).
La ubicación en la capacidad de configuración VirtIO es experimental.
Las palabras conservan las escrituras hasta el reset. No implementan
una conexión ni generan eventos de un host USB.

En recuperación se habilitaron solo las colas 0 y 1, con cuatro
cadenas pendientes en la primera, sin accesos a la nueva capacidad.
El arranque normal de la misma capa registró seis fallos de sondeo
de la cola 1. Se completaron 2257 solicitudes raíz y 30 AUX.
El firmware 79 registra el primer error de sondeo por activación.
En dos arranques normales consecutivos con la misma capa no se
reprodujo el fallo USB. La segunda vez AppleVPKeyStore recuperó
581 bytes de estado con d:0 y m:0. Ambas ejecuciones terminaron
en operations_xart.c:2569. Ni la causa del fallo intermitente USB
ni su relación con el aprovisionamiento están demostradas.

### Recepción DMA de una trama del host

Los ensayos 80 y 81 con firmware 79 no reprodujeron el rechazo USB
en dos arranques directos, recuperación y un arranque tras recuperación.
En el ensayo 82, `vma2_usb_receive` permite al transporte entregar una
trama ya formada al primer descriptor de escritura independiente de
la cola 0. Comprueba los permisos PCI y los destinos DMA mediante CTRR,
publica el tamaño y el índice usado y respeta NO_INTERRUPT. Devuelve
false si no hay búfer disponible. La prueba de placa usa datos sintéticos
y verifica que los errores de validación no avanzan la cola.

El arranque con 8 GiB y EAN nuevo completó 2256 solicitudes raíz y
38 AUX. Sin un emisor del host, permanecieron publicadas las cuatro
cadenas de recepción. No se inyectaron tramas en la VM. Falta determinar
el protocolo de los mensajes y conectar el emisor. BootPolicy indicó
que no recibió el manifiesto de política local. AppleVPKeyStore informó
de ausencia de la clave D y se repitió el pánico de derivación de M.
No se ha establecido causalidad entre estos avisos.

### Salida DMA de USB

El ensayo 83 añade `vma2_usb_transmit` para que un transporte local
pueda recoger una cadena de lectura de la cola 1 cuando esté preparado.
La asignación de la cola 1 a salida sigue siendo una hipótesis. El límite
de 128 KiB por trama se eligió por el tamaño observado en recepción.
La prueba de placa verifica dos fragmentos, el índice de completados
independiente de recepción y el rechazo de ciclos, direcciones fuera de
RAM, descriptores de escritura y exceso de tamaño.

En Golden Gate con 8 GiB y EAN nuevo quedaron cuatro cadenas en la
cola 0 y ninguna en la 1. No hubo errores de sondeo. Se completaron
2256 solicitudes raíz y 38 AUX antes del mismo pánico de derivación
de M. No hubo transporte conectado ni mensajes USB reales. Antes de
enviar eventos hace falta verificar su formato y su secuencia de inicio.

### Inicialización de EAN en el firmware

Para Golden Gate 26B131, añadir `--vma2-init-ean` junto a
`--vma2-aux SERIAL:GUID` en la configuración de una capa de prueba
con AUX de 32 MiB. Es opcional y sustituye al paso `--init-ean` de
Python. El firmware comprueba los 6 MiB de la región 6 antes de
escribir la cabecera en una región vacía, solicita la persistencia
y verifica la lectura. Si reconoce una cabecera con CRC válido
conserva el contenido. Si detecta una cabecera desconocida o datos
sin cabecera, detiene el arranque sin formatear. El firmware no crea
entradas de xART.

El ensayo 84 usó la misma capa temporal en dos arranques de 8 GiB.
El primero mostró `EAN initialized=true` y completó 38 solicitudes AUX
y 2256 de raíz. El segundo mostró `EAN initialized=false`, generación 2
de NVRAM y 6 solicitudes AUX y 2252 de raíz completadas. AppleVPKeyStore
recuperó 581 bytes de estado con d:0 y m:0. Ambos registraron EAN y se
detuvieron en `operations_xart.c:2569`. La persistencia comprobada no
resuelve la ausencia de la clave D.

### Inventario de LocalPolicy y creación de la clave D

Con la VM apagada, el ejemplo lee el disco alojado sin modificarlo.

```powershell
cargo run --offline --locked --target-dir target/auth-host -p stela-loader --example vma2_inventory -- --policy-probe $disco
```

El inventario enumera Preboot tanto en APFS como en iSC. Distingue
el grupo seleccionado de otros grupos y excluye las políticas de
recuperación del conjunto de candidatos de macOS. Una coincidencia de
grupo y hash no verifica la firma. Los errores de lectura de APFS se
propagan al buscar LocalPolicy para no confundirlos con una ruta ausente.

En el disco de Golden Gate 26B131, Preboot de APFS contiene el grupo
seleccionado sin directorio LocalPolicy. En iSC solo se encontró otro
grupo con una entrada de recuperación. No se publicó ninguna política
ajena. El ensayo 86 registró cero propiedades de manifiestos o de
política en los nodos correspondientes del árbol entregado a XNU.
El contador del ensayo 85 incluía por error la propiedad AAPL,phandle.

En una [traza pública de instalación VMA2 con Darwin 21.1.0](https://gist.github.com/nick-botticelli/d9ded6771b514a86ad4286a854fdd457)
se observa la creación de la clave D durante la preparación de los
sistemas de archivos protegidos (líneas 3275 a 3291), antes de escribir
la política de macOS (línea 4668). El orden de esa versión no prueba
el de Golden Gate. En recuperación, el ensayo 85 esperó la petición
del host sin ejecutar una instalación. No se ha comparado el arranque
con y sin una política válida para la misma VM.

### Solapamiento USB en los ensayos de política

En recuperación (85, cola 0) y en arranque normal (86, cola 1) el
controlador situó los anillos disponible y usado a 1024 y 1040 bytes
de los descriptores. Las 64 entradas requerían 132 bytes para el
anillo disponible. Se limita la oferta de cada cola USB a cuatro
entradas para que ocupe 12 bytes. La prueba de placa reproduce los
16 bytes de separación y comprueba el rechazo de tamaños superiores.

En el ensayo 87 con 8 GiB y la misma capa en ambos arranques, las
dos colas activas aceptaron cuatro entradas y la primera conservó
cuatro búferes pendientes. No se registraron errores de sondeo.
Recuperación completó 435 operaciones raíz y 16 AUX, y esperó al host.
El arranque normal completó 2256 y 30 respectivamente. Ambos árboles
carecían de filas en boot-object-manifests y asmb. AppleVPKeyStore
guardó 581 bytes con d:0 y m:0 durante el arranque normal, que acabó
en operations_xart.c:2569. La mejora del transporte no resolvió ese fallo.

### Golden Gate 26B131, ensayos VMA2 88 a 91

En la compilación `vma2-restore` la consulta USB se inicia al detectar
`waiting for host to trigger start of restore` en la consola inglesa.
El ensayo 88 obtuvo el descriptor de 18 bytes y el 89 activó la interfaz
de AppleUSBDeviceMux. En el 90, restored_external aceptó el socket local
62078 y abortó por ausencia de SerialNumber.

Al regenerar las dos imágenes con vma2_inventory, el árbol reserva 32
bytes si falta serial-number tras retirar las recetas. El firmware rellena
el hueco con una etiqueta STELA derivada del GUID de la partición virtual.
Las copias que conservan el GUID también conservan la etiqueta. No es
un certificado ni una identidad de hardware de Apple.

El ensayo 91 usó target/vma2-boot91.bin y target/vma2-boot91normal.bin
con los parámetros de target/v91.log y target/v91normal.log. Recuperación
recibió una trama QueryType completa sin la excepción. Terminó por límite
de ejecución con 435/435 operaciones de disco y 16/16 AUX. El arranque
normal en la misma capa completó 2253/2253 y 30/30. AppleVPKeyStore
informó de la ausencia de D y el kernel se detuvo en operations_xart.c:2569.
La consulta termina antes de StartRestore y create_protected_filesystems.
La variante Customer Erase Install requiere un destino desechable separado
de la instalación del usuario, con su propio AUX.

### Ensayo 92, validación de QueryType

El informe final decodifica la respuesta con límites de tamaño, profundidad
y número de nodos. El mismo validador de la sesión de restauración exige
Type com.apple.mobile.restored, RestoreProtocolVersion 15 y Result Success.
Golden Gate devolvió 236 bytes y cumplió los tres requisitos. El informe
solo imprime longitud y estado. Los valores [2, 1, 1] de la línea de fase
corresponden a la última transferencia USB, no al tamaño del plist.

Esta comprobación consume la respuesta al final del ensayo. Para continuar
con HardwareInfo hay que mantener el canal abierto y procesar la respuesta
durante la ejecución. El controlador de restauración actual usa otra ruta
y la configuración rechaza combinar restore_source con vma2_aux.

El arranque normal del ensayo 92 completó 2254/2254 operaciones del disco
y 30/30 de AUX. AppleVPKeyStore guardó d:0 y m:0. Durante select-boot-mode
se repitió el fallo al derivar M de D. La ausencia del manifiesto de
política local también aparece en el registro, sin demostrar causalidad.

### Ensayo 93, negociación en un disco independiente

El controlador VirtIO entrega las transferencias al mismo cliente USB que
implementa Ports en stela-runtime. La consulta de diagnóstico usa Framed,
conserva el canal entre QueryType y QueryValue y solo publica ChipID y
BoardID. La restauración y el diagnóstico tienen acceso excluyente a la
sesión. Una prueba con lecturas parciales verifica que se puede continuar
con el mismo canal al adjuntar el inventario.

Con 8 GiB de RAM invitada y un disco vacío sin padre, Golden Gate 26B131
respondió con chip 0xfe00 y placa 0x20, los de VirtualMac2,1 en la identidad
59 del IPSW local. El aviso sobre security-domain precedió a la respuesta
válida. El ensayo terminó al alcanzar su presupuesto tras 7/7 operaciones
de disco y 17/17 de AUX.

### Preparación de una restauración VMA2 aislada

1. Crear un destino nuevo con `vma2_aux.py --blank-gib 80 system.qcow2 --init-ean`.
   Omitir el disco base y cualquier AUX existente. Conservar ambos GUID
   generados. Comprobar la ausencia de backing file y que la partición
   raíz esté vacía antes de arrancar.
2. Ejecutar `vma2_source.py imagen.ipsw directorio-nuevo`. El script copia
   el IPSW a una partición GPT y genera payload.json y blocks.bin. Montar
   ipsw.raw en solo lectura con serial STELAIPSW. Los dos archivos de
   inventario van juntos en el volumen EFI. No se descargan claves ni se
   añaden respuestas AEA al inventario.
3. La compilación vma2-restore sin argumentos de instalación solo consulta
   el servicio. **--vma2-erase borra el destino seleccionado**. Usarlo solo
   con el disco independiente, su AUX, --restore-source y --restore-identity
   emitidos por el script y --restore-manifest apuntando a payload.json.
   El firmware verifica el perfil y los hashes del inventario. La separación
   de identificadores no demuestra que un destino esté vacío.

### Ensayo 94, StartRestore y rechazo de RootTicket

Se verificaron los 25 595 954 706 bytes de la copia del IPSW 26B131
contra el SHA-256 del archivo local. La VM sin red abrió la identidad 59
con hashes por bloque y negoció el protocolo 15. El controlador de
restauración usó directamente el cliente USB virtual. El instalador entró
en RESTORED y superó is_host_compatible.

En target/vma2-v94/serial.log, líneas 1627 a 1628, el invitado eligió
seguridad completa y solicitó un manifiesto personalizado. La sesión local
sin servicio de firma respondió a RecoveryOSRootTicketData y RootTicket
con el ticket global del IPSW. Su longitud de 4273 bytes y SHA-384
coinciden con el ticket de macOS Customer de vma2macosap. El primer paso
terminó con éxito (1702). En el segundo, el hash de arranque en el árbol
era cero y ramrod_ticket_update_verify devolvió RamrodErrorDomain/3
(1823 a 1828). El invitado comunicó un estado final de error (1976).

No se ejecutó create_protected_filesystems. La raíz siguió vacía al
compararla con una imagen de ceros tras la prueba. Este resultado no
demuestra qué papel tiene LocalPolicy en la creación de D. Para probar
la ruta de seguridad completa falta integrar la personalización legítima
del arranque de esta VM y su ticket con la sesión de restauración.
El ensayo no contactó con el servicio de firma ni con el App Store.

### Ensayo 95, dominio de seguridad de la placa

Para preparar la imagen de restauración, vma2_inventory contrasta CHIP,
BORD y SDOM del IM4M global con la identidad VMA2 del BuildManifest.
Publica el dominio coincidente como entero de 32 bits en /chosen/security-domain
y comprueba el árbol resultante. La comparación solo verifica coherencia
de metadatos. No autentica el manifiesto ni modifica el hash de arranque.

Con el mismo binario EFI del ensayo 94, 8 GiB y una capa temporal sobre
el disco de instalación independiente, HardwareInfo incluyó SecurityDomain=1
(target/vma2-v95/serial.log, línea 1425) y desapareció el aviso anterior.
Se mantuvo la solicitud de personalización en seguridad completa. El paso
update_ticket falló otra vez en las líneas 1828 a 1835 con RamrodErrorDomain/3.
Corregir el dominio por sí solo no permite llegar a create_protected_filesystems.

### Ensayo 96, identificador local del chip virtual

El ensayo 95 informó de UniqueChipID=0. Al preparar una imagen VMA2
sin identificador ni hash de arranque se reserva un campo de ocho bytes
junto con la serie local. El firmware usa el GUID de la partición exterior
para obtener una etiqueta estable en el espacio local de Stela. Una copia
que conserve el GUID comparte el identificador. No constituye una
credencial de Apple ni se transmite a un servicio de firma.

En target/vma2-v96/serial.log, línea 1423, HardwareInfo devolvió un
identificador enmascarado cuyo sufijo coincidió con el calculado. El dominio
siguió en 1 y los indicadores de producción y seguridad siguieron en false.
La solicitud de manifiesto personalizado se repitió (1626 a 1627) y
update_ticket falló con RamrodErrorDomain/3 (1829). No se alcanzó la
creación de los sistemas de archivos protegidos.

El constructor root_ticket_request de stela-runtime presupone un dispositivo
en producción con seguridad activa. No se usó para esta VM. La prueba
sin red no permite deducir qué contestaría el servidor de Apple.

### Ensayo 97, comprobación previa de HardwareInfo

Antes de StartRestore, la sesión VMA2 comprueba que UniqueChipID sea
distinto de cero y que SecurityDomain coincida con ApSecurityDomain de
la identidad seleccionada. Si se configura el cliente de firma de
producción, también se exige que el ECID y los modos de producción y
seguridad declarados por el invitado coincidan con los de la solicitud.
La comprobación no cambia los indicadores del invitado.

Las imágenes preparadas en los ensayos 95 y 96 son idénticas por SHA-256.
Golden Gate ya reservaba ocho bytes a cero para unique-chip-id. Al usar
la imagen 95 con el firmware nuevo, este rellenó el campo y el instalador
superó is_host_compatible. La prueba negativa con ID cero se cubrió en
Rust, no en la VM. El ensayo 97 sin red terminó otra vez en update_ticket
con RamrodErrorDomain/3. No se conectó el disco de uso habitual.

### Análisis de las dos solicitudes de ticket del ensayo 97

Las líneas 1556 y 1714 de target/vma2-v97/serial.log muestran que tanto
RecoveryOSRootTicketData como RootTicket llegan sin Arguments. La ruta
con firma seleccionaba la raíz AP en ambos casos al faltar IsRecoveryOS.
Ahora el primer tipo selecciona explícitamente RecoveryOs. Una prueba
con transporte simulado reproduce el orden observado y verifica que hay
dos consultas y que las repeticiones usan las dos entradas de caché.

La sesión sin firma del ensayo 97 siguió otra ruta. Al comparar los DGST
del IM4M global de macOS Customer con la identidad 59 de 26B131, el
inventario encontró KernelCache, pero no RestoreKernelCache, RestoreRamDisk
ni RestoreTrustCache (target/v99.log). Esto distingue los componentes que
figuran en el ticket. No es una validación de firma ni identifica la
comprobación interna exacta que devolvió RamrodErrorDomain/3.

### Retorno a J473DEV y separación de clientes

La configuración de macos-tahoe-arm64 volvió a apuntar a
stambha-j473-pcie-v13.img después del último arranque VMAPPLE del
registro compartido. Su SHA-256 coincide con el de la imagen J473 v13
preparada localmente. La autoprueba VMA2 de ese firmware precede al
arranque J473DEV con núcleo T8112 (serial.log, líneas 310070 a 310410).

La restauración de desarrollo registró AMFDRDataRecoverCurrentDevice
con error 10 tanto para sealData=false como para sealData=true (líneas
4756 y 6448). La línea 16653 confirma FDR sin aprovisionar al terminar
la instalación. No se ha establecido una dependencia causal entre FDR
y ADIProvisioningEnd. Esta observación es anterior a los intentos de sesión.

* App Store. En la ventana del intento del día 27 hubo siete secuencias
  completas con -43004. También las hubo sin interacción del usuario.
  adi.sh informa de identityErrorsPerSuccess para comparar los errores
  de identidad con finales correctos precedidos por HTTP 200 y Start.
  Los finales sueltos no entran en la comparación.
* iCloud. Registrar el momento de la acción en Ajustes y el resultado
  específico de ese servicio en su propia ventana.
* Xcode. Registrar por separado la acción en Cuentas, el resultado de
  autenticación y cualquier error posterior de acceso al equipo.

Las ventanas de akd y adid son compartidas. Un conteo temporal no asigna
un error a un cliente y una ventana sin finales correctos no aporta un
control positivo.

## Comprobaciones pendientes

1. Probar la desencapsulación y el ciclo de vida de un elemento temporal del llavero desde macOS.
2. Comprobar la persistencia tras reiniciar el invitado con una referencia
   de prueba. Los ensayos de recarga de la bolsa en Rust y la reapertura
   en un único proceso de macOS cubren partes distintas de esa prueba.
3. Medir por servicio, operación y resultado con marcas de tiempo monotónicas.
   Evitar `--sep-observe` en sesiones reales. El [diario detallado](src/sep/observe.rs)
   puede recoger hasta 4096 bytes del búfer de entrada. No recopilar cuerpos,
   identificadores de cuenta, certificados, material de claves ni códigos de acceso.
4. Cuando funcionen los ensayos locales, comparar dos ejecuciones con el mismo
   estado inicial y una única diferencia funcional. Separar el control local
   de la comprobación en línea. Buscar en una reproducción autorizada si
   cambia el primer fallo ADI junto con la operación concreta del SEP.
   Ante 503, interrumpir los intentos y respetar los tiempos de espera.
   Una VM admitida por Apple con identidad propia puede servir de referencia
   de comportamiento, pero cambiar de plataforma modifica varias variables.
   No transferir identidades, claves o registros de aprovisionamiento.
