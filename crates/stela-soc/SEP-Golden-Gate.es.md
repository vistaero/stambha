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

## Qué funciona y dónde están los límites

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

## Evidencia del fallo de App Store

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

## Orden recomendado de implementación

1. Reproducir el constructor P-256 de usuario de clase 10 y política
   predeterminada con datos sintéticos. Completar creación, apertura y firma
   con referencias opacas ligadas a la bolsa de claves del usuario y a la VM.
   Probar el bloqueo previo al primer desbloqueo, una bolsa distinta, el
   reinicio y la revocación. Mantener el rechazo de políticas desconocidas.
   La [API pública de Apple](https://developer.apple.com/documentation/security/protecting-keys-with-the-secure-enclave)
   permite separar las pruebas de firma de las de acuerdo de claves.
2. Ensayar por separado las políticas adicionales que pide `ctkd` y la
   solicitud de `secd`. No basta con admitir otro número de tipo. Verificar
   las condiciones de uso y la autorización antes de publicar una clave.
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
