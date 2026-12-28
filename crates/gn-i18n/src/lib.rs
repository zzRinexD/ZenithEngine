//! Internacionalización de textos visibles al usuario (D66/D80/D150).
//!
//! Ningún literal visible al usuario vive en `gn-editor`: todo pasa por un
//! [`TextKey`] resuelto aquí. El inglés es el idioma nativo (por defecto) y
//! hay doce idiomas LTR disponibles en [`Locale`]. Añadir un idioma es añadir
//! una variante a [`Locale`] y su tabla. Sin dependencias: compila en
//! cualquier destino del motor.

/// Idiomas disponibles. El inglés es el nativo desde 5g.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Locale {
    /// Inglés (idioma nativo del editor y del runtime).
    #[default]
    English,
    /// Español.
    Spanish,
    /// Portugués.
    Pt,
    /// Francés.
    Fr,
    /// Italiano.
    It,
    /// Alemán.
    De,
    /// Ruso.
    Ru,
    /// Polaco.
    Pl,
    /// Japonés.
    Ja,
    /// Chino simplificado.
    ZhHans,
    /// Chino tradicional.
    ZhHant,
    /// Coreano.
    Ko,
}

impl Locale {
    /// Código corto del idioma (`"en"`, `"es"`, `"pt"`, …).
    pub fn code(self) -> &'static str {
        match self {
            Locale::English => "en",
            Locale::Spanish => "es",
            Locale::Pt => "pt",
            Locale::Fr => "fr",
            Locale::It => "it",
            Locale::De => "de",
            Locale::Ru => "ru",
            Locale::Pl => "pl",
            Locale::Ja => "ja",
            Locale::ZhHans => "zh-Hans",
            Locale::ZhHant => "zh-Hant",
            Locale::Ko => "ko",
        }
    }

    /// Nombre nativo del idioma (para el desplegable de Preferencias).
    pub fn native_name(self) -> &'static str {
        match self {
            Locale::English => "English",
            Locale::Spanish => "Español",
            Locale::Pt => "Português",
            Locale::Fr => "Français",
            Locale::It => "Italiano",
            Locale::De => "Deutsch",
            Locale::Ru => "Русский",
            Locale::Pl => "Polski",
            Locale::Ja => "日本語",
            Locale::ZhHans => "简体中文",
            Locale::ZhHant => "繁體中文",
            Locale::Ko => "한국어",
        }
    }

    /// Todos los idiomas disponibles.
    pub const ALL: [Locale; 12] = [
        Locale::English,
        Locale::Spanish,
        Locale::Pt,
        Locale::Fr,
        Locale::It,
        Locale::De,
        Locale::Ru,
        Locale::Pl,
        Locale::Ja,
        Locale::ZhHans,
        Locale::ZhHant,
        Locale::Ko,
    ];

    /// Idioma por su código corto (`"en"`, `"es"`, `"pt"`, …, sin distinguir
    /// mayúsculas ni espacios). `None` si no se reconoce.
    pub fn from_code(code: &str) -> Option<Self> {
        let normalized = code.trim();
        let lower = normalized.to_ascii_lowercase();
        match lower.as_str() {
            "en" | "en-us" | "en-gb" => Some(Locale::English),
            "es" | "es-es" | "es-mx" => Some(Locale::Spanish),
            "pt" | "pt-br" | "pt-pt" => Some(Locale::Pt),
            "fr" | "fr-fr" => Some(Locale::Fr),
            "it" | "it-it" => Some(Locale::It),
            "de" | "de-de" => Some(Locale::De),
            "ru" | "ru-ru" => Some(Locale::Ru),
            "pl" | "pl-pl" => Some(Locale::Pl),
            "ja" | "ja-jp" => Some(Locale::Ja),
            "zh" | "zh-cn" | "zh-hans" | "zh-sg" => Some(Locale::ZhHans),
            "zh-tw" | "zh-hk" | "zh-hant" | "zh-mo" => Some(Locale::ZhHant),
            "ko" | "ko-kr" => Some(Locale::Ko),
            _ => None,
        }
    }
}

/// Clave de un texto visible al usuario. El conjunto es cerrado y tipado:
/// añadir un texto nuevo exige una clave aquí y su traducción en `spanish`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextKey {
    /// Título de la ventana del editor.
    AppTitle,
    /// Panel de jerarquía de la escena (`docs/EDITOR_DESIGN.md`).
    Hierarchy,
    /// Panel de explorador de archivos del proyecto.
    Explorer,
    /// Panel de componentes/inspector de la entidad seleccionada.
    Components,
    /// Panel central con la escena 3D.
    Viewport,
    /// Marcador del Explorador mientras no lista archivos (etapa 1).
    ExplorerPlaceholder,
    /// Marcador del inspector sin selección (etapas 1-2).
    NoSelection,
    /// Nombre de la entidad plano de la escena de demostración.
    DemoPlane,
    /// Nombre de la entidad cubo de la escena de demostración.
    DemoCube,
    /// Nombre del segundo cubo de la escena por defecto.
    DemoCubeSecond,
    /// Nombre de la primitiva cubo en menús y desplegables (crear entidad,
    /// fuente de malla): el mismo en cualquier escena.
    PrimitiveCube,
    /// Nombre de la esfera creable desde la Jerarquía (5h).
    DemoSphere,
    /// Nombre de la cápsula creable desde la Jerarquía (5h).
    DemoCapsule,
    /// Nombre de la entidad vacía creable (sin componentes).
    DemoEmpty,
    /// Nombre de la carpeta organizativa creable.
    DemoFolder,
    /// Aviso del Inspector al seleccionar una carpeta.
    FolderNoComponents,
    /// Nombre de la cámara creable desde la Jerarquía.
    DemoCamera,
    /// Nombre de la entidad luz de la escena de demostración.
    DemoLight,
    /// Nombre de la segunda luz (contraluz) con `--second-light` (4e etapa 2).
    DemoLightSecondary,
    /// Padre de la demo jerárquica (`--demo-hierarchy`, 5h).
    DemoParent,
    /// Hijos del padre de la demo jerárquica (5h).
    DemoChild,
    /// Ítem «Eliminar» del menú contextual de la Jerarquía (5h).
    DeleteEntity,
    /// Ítem «Duplicar» del menú contextual de la Jerarquía.
    DuplicateEntity,
    /// Ítem «Color de carpeta» del menú contextual de una carpeta.
    FolderColor,
    /// Muestra «Predeterminado» de la paleta de carpetas.
    FolderColorDefault,
    /// Nombres de los colores de la paleta de carpetas.
    FolderColorRed,
    FolderColorOrange,
    FolderColorYellow,
    FolderColorGreen,
    FolderColorCyan,
    FolderColorBlue,
    FolderColorPurple,
    FolderColorPink,
    FolderColorGray,
    /// Etiquetas de los canales del selector de color.
    ChannelR,
    ChannelG,
    ChannelB,
    /// Etiqueta del campo HEX del selector de color.
    HexField,
    /// Casilla de sombra del Inspector de la luz (4e etapa 2).
    ShadowCasting,
    /// Etiqueta de la posición editable en el Inspector (etapa 3).
    Position,
    /// Ejes de la posición editable.
    AxisX,
    AxisY,
    AxisZ,
    /// Etiqueta de la rotación mostrada en solo lectura.
    Rotation,
    /// Etiqueta de la escala mostrada en solo lectura.
    Scale,
    /// Nombre del componente Transform en el Inspector (5b).
    ComponentTransform,
    /// Nombre del componente de malla en el Inspector.
    ComponentMesh,
    /// Material del componente de malla (solo lectura).
    ComponentMaterial,
    /// Estado «Ninguno» de un componente Mesh sin fuente asignada.
    Unassigned,
    /// Nombre del componente de luz en el Inspector.
    ComponentLight,
    /// Nombre del componente de textura en el Inspector.
    ComponentTexture,
    /// Modo de mapeo de la textura (Repeat/Clamp).
    TextureWrapMode,
    /// Repetición (tiling) de la textura.
    TextureTiling,
    /// Desplazamiento UV de la textura.
    TextureOffset,
    /// Rotación UV de la textura (grados).
    TextureUvRotation,
    /// Modo Repeat de la textura.
    TextureWrapRepeat,
    /// Modo Clamp de la textura.
    TextureWrapClamp,
    /// Nombre del componente de cámara en el Inspector.
    ComponentCamera,
    /// Nombre del componente Collider en el Inspector.
    ComponentCollider,
    /// Nombre del componente Physics en el Inspector.
    ComponentPhysics,
    /// Nombre del componente UI en el Inspector.
    ComponentUi,
    /// Nombre del componente Transform2D en el Inspector.
    ComponentTransform2D,
    /// Etiqueta de la presencia de una UI (incidental o diegética).
    UiPresence,
    /// Interruptor global: mostrar la previsualización de UI en el Viewport.
    ShowUi,
    /// Interruptor: mostrar la UI del editor en el Viewport (modo edición).
    ShowEditorUi,
    /// Interruptor: mostrar la UI del juego en el Viewport (PlayMode).
    ShowGameUi,
    /// Casilla por entidad: mostrar esta UI en el Viewport en edición.
    ShowInViewport,
    /// UI de pantalla (HUD), siempre en el plano XY.
    UiPresenceIncidental,
    /// UI dentro del mundo 3D, con plano elegible.
    UiPresenceDiegetic,
    /// Capa de dibujo de la UI.
    UiLayer,
    /// Tamaño del rectángulo 2D.
    UiSize,
    /// Plano de dibujo de la UI.
    UiPlane,
    /// Plano XY (pantalla).
    UiPlaneXy,
    /// Plano XZ (suelo).
    UiPlaneXz,
    /// Plano ZY (lateral).
    UiPlaneZy,
    /// Ancho del rectángulo 2D.
    UiWidth,
    /// Alto del rectángulo 2D.
    UiHeight,
    /// Entidad UI creable desde la Jerarquía.
    DemoUi,
    /// Aviso al intentar mezclar componentes 2D y 3D.
    IncompatibleSpatial,
    /// Etiqueta de la forma del collider.
    ColliderShape,
    /// Forma caja del collider.
    ShapeBox,
    /// Forma esfera del collider.
    ShapeSphere,
    /// Forma cápsula del collider.
    ShapeCapsule,
    /// Forma malla del collider.
    ShapeMesh,
    /// Forma plano (semiespacio infinito) del collider.
    ShapePlane,
    /// Subsección de transformación local del collider.
    ColliderTransform,
    /// Desplazamiento local del collider.
    ColliderOffset,
    /// Fricción del collider.
    Friction,
    /// Rebote del collider.
    Restitution,
    ContactOffset,
    /// Marca de disparador del collider.
    IsTrigger,
    /// Tipo de cuerpo rígido del componente Physics.
    BodyType,
    /// Cuerpo dinámico.
    BodyDynamic,
    /// Cuerpo estático.
    BodyStatic,
    /// Cuerpo cinemático.
    BodyKinematic,
    /// Masa del cuerpo en kg.
    Mass,
    /// Usar la gravedad del mundo.
    UseGravity,
    /// ¿Se puede empujar el cuerpo?
    Pushable,
    /// Bloqueo de rotación por eje.
    FreezeRotation,
    /// Título del desplegable de ajustes del Viewport.
    ViewportSettings,
    /// Cabecera de sección del desplegable de ajustes.
    SectionSceneViewport,
    /// Opción: mostrar las formas de colisión en el Viewport.
    ShowColliders,
    /// Etiqueta de la proyección de la cámara.
    Projection,
    /// Proyección en perspectiva.
    Perspective,
    /// Proyección ortográfica.
    Orthographic,
    /// Campo de visión vertical (grados).
    FieldOfView,
    /// Altura visible del mundo con proyección ortográfica.
    OrthographicSize,
    /// Plano cercano de recorte.
    NearPlane,
    /// Plano lejano de recorte.
    FarPlane,
    /// Marca de cámara principal.
    MainCamera,
    /// Aviso de la pestaña Cámara sin cámara activa en la escena.
    NoActiveCamera,
    /// Botón de iniciar el Modo Play.
    Play,
    /// Botón de detener el Modo Play.
    StopPlay,
    /// Estado «en ejecución» del Modo Play.
    Playing,
    /// Aviso al intentar iniciar el Modo Play sin cámara activa.
    NoActiveCameraForPlay,
    /// Botón de pausar la simulación.
    Pause,
    /// Botón de reanudar la simulación pausada.
    Resume,
    /// Botón de avanzar un paso fijo.
    Step,
    /// Aviso de que el modelo elegido no trae textura embebida.
    NoEmbeddedTexture,
    /// Botón rápido para usar la textura base del modelo de la malla.
    UseModelTexture,
    /// Color de la luz (editable desde 4e etapa 2).
    LightColor,
    /// Intensidad de la luz (editable desde 4e etapa 2).
    LightIntensity,
    /// Canal rojo del color de la luz (4e revisión: R/G/B, no X/Y/Z).
    ColorRed,
    /// Canal verde del color de la luz.
    ColorGreen,
    /// Canal azul del color de la luz.
    ColorBlue,
    /// Botón de restablecer el Transform.
    Reset,
    /// Herramienta de mover del gizmo del Viewport (5c).
    ToolMove,
    /// Herramienta de rotar del gizmo del Viewport (5c).
    ToolRotate,
    /// Herramienta de escalar del gizmo del Viewport (5c).
    ToolScale,
    /// Nombre mostrado para una entidad sin nombre en la Jerarquía (5d).
    UnnamedEntity,
    /// Aviso de que la selección está dentro de una fila plegada (5d).
    HierarchySelectedHidden,
    /// Aviso de que Escalar no aplica a la entidad seleccionada (5e).
    ToolScaleUnavailable,
    /// Botón de la barra de menú superior (menú Archivo: Guardar/Abrir).
    FileMenu,
    /// Ítem «Guardar» del menú Archivo (guardar escena).
    SaveScene,
    /// Ítem «Abrir» del menú Archivo (cargar escena).
    OpenScene,
    /// Ítem «Abrir proyecto…» del menú Archivo (cargar proyecto).
    OpenProject,
    /// Ítem «Nuevo proyecto…» del menú Archivo (crear proyecto).
    NewProject,
    /// Ítem «Exportar…» del menú Archivo (empaquetar el juego).
    ExportGame,
    /// Título del modal de exportación.
    ExportTitle,
    /// Campo «Nombre del juego».
    GameName,
    /// Campo «Carpeta de salida».
    OutputFolder,
    /// Botón «Elegir…» de la carpeta de salida.
    Browse,
    /// Selector «Modo de ventana».
    WindowMode,
    /// Opción de ventana 1280x720.
    WindowMode1280,
    /// Opción de ventana 1920x1080.
    WindowMode1920,
    /// Opción de ventana maximizada.
    WindowModeMaximized,
    /// Opción de pantalla completa.
    WindowModeFullscreen,
    /// Botón «Exportar».
    Export,
    /// Estado: compilando el runtime.
    ExportCompiling,
    /// Estado: empaquetando.
    ExportPackaging,
    /// Estado: exportación terminada.
    ExportDone,
    /// Estado: la exportación falló.
    ExportFailed,
    /// Botón «Descartar» del aviso de cambios sin guardar.
    Discard,
    /// Título del aviso de cambios sin guardar al cambiar de escena o proyecto.
    UnsavedChanges,
    /// Ítem «Nueva escena» del menú contextual del Explorador.
    NewScene,
    /// Ítem «Renombrar» del menú contextual del Explorador.
    Rename,
    /// Ítem «Eliminar» del menú contextual del Explorador.
    Delete,
    /// Botón «Cancelar» de los diálogos del editor.
    Cancel,
    /// Marcador del campo de búsqueda del Explorador.
    Search,
    /// Vista de cuadrícula del Explorador.
    ViewGrid,
    /// Vista de lista del Explorador.
    ViewList,
    /// Tamaño de los iconos de la cuadrícula del Explorador.
    IconSize,
    /// Aviso al arrastrar archivos externos sobre el Explorador.
    DropToImport,
    /// Contador del Explorador con un solo elemento.
    ElementOne,
    /// Contador del Explorador con varios elementos.
    ElementMany,
    /// Tipo de archivo de escena en el diálogo nativo.
    SceneFileType,
    /// Etiqueta del resumen de configuración del juego en el asistente.
    ExportSummary,
    /// Botón rápido para abrir la configuración del juego (zen.config).
    ExportOpenSettings,
    /// Etiqueta: escenas a incluir en la build.
    ExportScenes,
    /// Etiqueta: plataforma de destino.
    ExportPlatform,
    /// Plataforma: Windows x64 (activa).
    ExportPlatformWindows,
    /// Plataforma: Linux (preparación).
    ExportPlatformLinux,
    /// Plataforma: Android (preparación).
    ExportPlatformAndroid,
    /// Etiqueta para opciones no disponibles aún.
    ExportComingSoon,
    /// Modo de distribución: empaquetado binario (game.zpak).
    ExportModePacked,
    /// Modo de distribución: carpeta abierta (depuración/mods).
    ExportModeOpenFolder,
    /// Etiqueta del archivo empaquetado.
    ExportZpakFile,
    /// Incrustar icono .ico en el ejecutable Windows.
    ExportEmbedIcon,
    /// Raíz de la escena en la Jerarquía (contenedor de todo).
    WorldRoot,
    /// Espacio local del Transform en el Inspector.
    TransformSpaceLocal,
    /// Espacio global del Transform en el Inspector.
    TransformSpaceGlobal,
    /// Transformación global del padre (solo lectura).
    Parental,
    /// Botón para limpiar la matriz padre-inversa de una entidad.
    ClearParentInverse,
    /// Título del selector de color flotante de la luz.
    ColorPicker,
    /// Formato HEX del campo de color.
    Hex,
    /// Botón de copiar el HEX al portapapeles.
    Copy,
    /// Nombre del componente Script en el Inspector.
    ComponentScript,
    /// Tarjeta de script sin archivo asignado.
    NoScript,
    /// Etiqueta del archivo de un componente Script.
    ScriptPath,
    /// Botón que crea un archivo .lua nuevo.
    CreateScript,
    /// Nombre del archivo .lua a crear.
    ScriptName,
    /// Botón de confirmar la creación.
    Create,
    /// Botón de recargar el script (variables públicas).
    Reload,
    /// Título de las variables públicas de un script.
    ScriptVariables,
    /// Mover un elemento una posición arriba.
    MoveUp,
    /// Mover un elemento una posición abajo.
    MoveDown,
    /// Aviso: crear scripts requiere un proyecto abierto.
    ScriptNoProject,
    /// Botón «Editar» de una tarjeta Script: abre su `.lua` en el editor.
    Edit,
    /// Indicador de línea del cursor en el editor de código.
    Line,
    /// Indicador de columna del cursor en el editor de código.
    Column,
    /// Botón «Guardar» del editor de código.
    Save,
    /// Confirmación tras guardar un archivo.
    Saved,
    /// Cerrar una pestaña o un aviso.
    Close,
    /// Botón/panel de preferencias del editor.
    Preferences,
    /// Etiqueta del selector de idioma.
    Language,
    /// Nombre del idioma inglés en el selector.
    LanguageEnglish,
    /// Nombre del idioma español en el selector.
    LanguageSpanish,
    /// Tipo de luz en el Inspector.
    LightType,
    /// Luz de punto (menú de creación e Inspector).
    PointLight,
    /// Luz focal (menú de creación e Inspector).
    SpotLight,
    /// Luz de cuadrado/área (menú de creación e Inspector).
    AreaLight,
    /// Alcance de una luz de punto, foco o área.
    LightRange,
    /// Ángulo interior del cono del foco.
    LightInnerAngle,
    /// Ángulo exterior del cono del foco.
    LightOuterAngle,
    /// Lado del cuadrado de la luz de área.
    LightAreaSize,
    /// Opción: mostrar las entidades lógicas (cámaras, luces) en el
    /// Viewport (D140).
    ShowLogicalEntities,
    /// Opción: mostrar la iluminación completa del mundo (luces
    /// direccionales y sombras) en el Viewport (D140).
    ShowLighting,
    /// Ítem «Cambiar nombre» del menú contextual de la Jerarquía (D140).
    ChangeName,
    /// Pestaña del panel inferior: Consola.
    Console,
    /// Pestaña de la consola: Errores / Logs.
    ConsoleLogs,
    /// Pestaña de la consola: Terminal.
    ConsoleTerminal,
    /// Filtro de la consola: todos los niveles.
    ConsoleFilterAll,
    /// Filtro de la consola: avisos.
    ConsoleFilterWarnings,
    /// Filtro de la consola: errores.
    ConsoleFilterErrors,
    /// Filtro de la consola: información.
    ConsoleFilterInfo,
    /// Placeholder del campo de búsqueda de la consola.
    ConsoleSearchPlaceholder,
    /// Botón de la consola: limpiar registros.
    ConsoleClear,
    /// Botón de la consola: copiar todo al portapapeles.
    ConsoleCopyAll,
    /// Estado vacío de la lista de registros.
    ConsoleNoLogs,
    /// Enlace de una tarjeta de consola: abrir en el editor.
    ConsoleOpenInEditor,
    /// Palabra "error" en singular.
    ConsoleErrorSingular,
    /// Palabra "errores" en plural.
    ConsoleErrorPlural,
    /// Palabra "advertencia" en singular.
    ConsoleWarningSingular,
    /// Palabra "advertencias" en plural.
    ConsoleWarningPlural,
    /// Etiqueta del pie de la consola: runtime de Lua.
    ConsoleLuaRuntime,
    /// Terminal del SO: título de la pestaña.
    TerminalTitle,
    /// Terminal del SO: mensaje de bienvenida.
    TerminalWelcome,
    /// Terminal del SO: placeholder de la entrada.
    TerminalPlaceholder,
    /// Terminal del SO: prefijo del prompt.
    TerminalPromptPrefix,
    /// Terminal del SO: comando ayudante resaltado en el bienvenida.
    TerminalHelpHint,
    /// Terminal del SO: botón limpiar salida.
    TerminalClearOutput,
    /// Terminal del SO: botón copiar salida al portapapeles.
    TerminalCopyOutput,
    /// Terminal del SO: botón opciones/ruta actual.
    TerminalOptions,
    /// Título del panel flotante de configuración del juego.
    SettingsTitle,
    /// Campo «Nombre del juego / .exe».
    SettingsGameName,
    /// Campo «Título de la ventana».
    SettingsWindowTitle,
    /// Campo «Ruta del icono .ico».
    SettingsIconPath,
    /// Selector «Modo de ventana».
    SettingsWindowMode,
    /// Opción ventana normal.
    SettingsWindowModeWindowed,
    /// Opción ventana maximizada.
    SettingsWindowModeMaximized,
    /// Opción pantalla completa sin bordes.
    SettingsWindowModeBorderlessFullscreen,
    /// Opción pantalla completa.
    SettingsWindowModeFullscreen,
    /// Campo «Resolución inicial».
    SettingsResolution,
    /// Campo «Ancho».
    SettingsResolutionWidth,
    /// Campo «Alto».
    SettingsResolutionHeight,
    /// Selector «Escena de arranque».
    SettingsStartScene,
    /// Botón «Examinar…» del icono .ico.
    SettingsBrowseIcon,
    /// Marcador de escena de arranque por defecto («(primera escena)»).
    FirstSceneDefault,
    /// Valor vacío mostrado entre paréntesis («(ninguno)»).
    NoneOption,
    /// Botón para abrir la carpeta de salida al terminar una exportación.
    OpenFolder,
    /// Filtro del diálogo nativo para elegir el icono `.ico` de Windows.
    WindowsIconFilter,
    /// Estado: el icono `icon.ico` del proyecto está listo.
    IconReady,
    /// Estado: no se encuentra el icono configurado del proyecto.
    IconNotFound,
    /// Insignia de severidad informativa en la consola.
    ConsoleBadgeInfo,
    /// Insignia de severidad de advertencia en la consola.
    ConsoleBadgeWarn,
    /// Insignia de severidad de error en la consola.
    ConsoleBadgeError,
    /// Terminal: error al enviar una línea vacía.
    TerminalCommandEmpty,
    /// Terminal: orden `zenith` desconocida.
    TerminalUnknownCommand,
    /// Terminal: uso general de `zenith`.
    TerminalUsageSubcommand,
    /// Terminal: uso de `zenith create`.
    TerminalUsageCreate,
    /// Terminal: falta el valor de `--name`.
    TerminalNameRequiresValue,
    /// Terminal: falta el vector de `--position`.
    TerminalPositionRequiresXyz,
    /// Terminal: falta el vector de `--rotation`.
    TerminalRotationRequiresXyz,
    /// Terminal: falta el vector de `--scale`.
    TerminalScaleRequiresXyz,
    /// Terminal: coordenada (`x`/`y`/`z`) no numérica.
    TerminalInvalidCoordinate,
    /// Terminal: opción desconocida de `zenith create`.
    TerminalUnknownFlag,
    /// Terminal: uso de `zenith move`.
    TerminalUsageMove,
    /// Terminal: uso de `zenith rotate`.
    TerminalUsageRotate,
    /// Terminal: uso de `zenith scale`.
    TerminalUsageScale,
    /// Terminal: uso de `zenith delete`.
    TerminalUsageDelete,
    /// Terminal: subcomando desconocido de `zenith`.
    TerminalUnknownSubcommand,
    /// Terminal: confirmación de cambio de directorio.
    TerminalChangedDirectory,
    /// Terminal: el directorio solicitado no existe.
    TerminalDirectoryNotFound,
    /// Terminal: no se pudo lanzar el proceso del sistema.
    TerminalSpawnFailed,
    /// Nombre de juego por defecto si el proyecto no define ninguno.
    DefaultGameName,
    /// Exportación: error de entrada del paquete `.zpak`.
    ExportZpakError,
    /// Exportación: falta el ejecutable del runtime.
    ExportRuntimeMissing,
    /// Exportación: no se pudo crear un archivo o carpeta.
    ExportCreateFailed,
    /// Exportación: no se pudo copiar el runtime.
    ExportCopyRuntimeFailed,
    /// Exportación: no se pudo leer el manifiesto del proyecto.
    ExportReadManifestFailed,
    /// Exportación: no se pudo escribir el manifiesto exportado.
    ExportWriteManifestFailed,
    /// Exportación: no se pudo crear `game.zpak`.
    ExportCreateZpakFailed,
    /// Exportación: no se pudo serializar `zen.config`.
    ExportSerializeConfigFailed,
    /// Exportación: no se pudo leer un archivo del proyecto.
    ExportReadFileFailed,
    /// Exportación: no se pudo escribir `zen.config`.
    ExportWriteConfigFailed,
    /// Exportación: no se pudo copiar un archivo del proyecto.
    ExportCopyFileFailed,
    /// Exportación: falta una carpeta requerida.
    ExportFolderMissing,
    /// Exportación: una entrada de directorio no se pudo leer.
    ExportUnreadableEntry,
    /// Exportación: no se pudo copiar un archivo.
    ExportCopyFailed,
    /// Exportación: prefijo de ruta seguido del error del sistema.
    ExportPathError,
    /// Exportación: ruta relativa inválida.
    ExportInvalidPath,
    /// Exportación: no se pudo lanzar `cargo`.
    ExportCargoSpawnFailed,
    /// Exportación: falló `cargo build --release`.
    ExportCargoBuildFailed,
    /// Exportación: error al esperar el proceso de `cargo`.
    ExportCargoFailed,
}

impl TextKey {
    /// Todas las claves, para tests de cobertura de traducción.
    pub const ALL: [TextKey; 304] = [
        TextKey::AppTitle,
        TextKey::Hierarchy,
        TextKey::Explorer,
        TextKey::Components,
        TextKey::Viewport,
        TextKey::ExplorerPlaceholder,
        TextKey::NoSelection,
        TextKey::DemoPlane,
        TextKey::DemoCube,
        TextKey::DemoCubeSecond,
        TextKey::PrimitiveCube,
        TextKey::DemoSphere,
        TextKey::DemoCapsule,
        TextKey::DemoEmpty,
        TextKey::DemoFolder,
        TextKey::FolderNoComponents,
        TextKey::DemoCamera,
        TextKey::DemoLight,
        TextKey::DemoLightSecondary,
        TextKey::DemoParent,
        TextKey::DemoChild,
        TextKey::DeleteEntity,
        TextKey::DuplicateEntity,
        TextKey::FolderColor,
        TextKey::FolderColorDefault,
        TextKey::FolderColorRed,
        TextKey::FolderColorOrange,
        TextKey::FolderColorYellow,
        TextKey::FolderColorGreen,
        TextKey::FolderColorCyan,
        TextKey::FolderColorBlue,
        TextKey::FolderColorPurple,
        TextKey::FolderColorPink,
        TextKey::FolderColorGray,
        TextKey::ChannelR,
        TextKey::ChannelG,
        TextKey::ChannelB,
        TextKey::HexField,
        TextKey::ShadowCasting,
        TextKey::Position,
        TextKey::AxisX,
        TextKey::AxisY,
        TextKey::AxisZ,
        TextKey::Rotation,
        TextKey::Scale,
        TextKey::ComponentTransform,
        TextKey::ComponentMesh,
        TextKey::ComponentMaterial,
        TextKey::Unassigned,
        TextKey::ComponentLight,
        TextKey::ComponentTexture,
        TextKey::TextureWrapMode,
        TextKey::TextureTiling,
        TextKey::TextureOffset,
        TextKey::TextureUvRotation,
        TextKey::TextureWrapRepeat,
        TextKey::TextureWrapClamp,
        TextKey::ComponentCamera,
        TextKey::ComponentCollider,
        TextKey::ComponentPhysics,
        TextKey::ComponentUi,
        TextKey::ComponentTransform2D,
        TextKey::UiPresence,
        TextKey::ShowUi,
        TextKey::ShowEditorUi,
        TextKey::ShowGameUi,
        TextKey::ShowInViewport,
        TextKey::UiPresenceIncidental,
        TextKey::UiPresenceDiegetic,
        TextKey::UiLayer,
        TextKey::UiSize,
        TextKey::UiPlane,
        TextKey::UiPlaneXy,
        TextKey::UiPlaneXz,
        TextKey::UiPlaneZy,
        TextKey::UiWidth,
        TextKey::UiHeight,
        TextKey::DemoUi,
        TextKey::IncompatibleSpatial,
        TextKey::ColliderShape,
        TextKey::ShapeBox,
        TextKey::ShapeSphere,
        TextKey::ShapeCapsule,
        TextKey::ShapeMesh,
        TextKey::ShapePlane,
        TextKey::ColliderTransform,
        TextKey::ColliderOffset,
        TextKey::Friction,
        TextKey::Restitution,
        TextKey::ContactOffset,
        TextKey::IsTrigger,
        TextKey::BodyType,
        TextKey::BodyDynamic,
        TextKey::BodyStatic,
        TextKey::BodyKinematic,
        TextKey::Mass,
        TextKey::UseGravity,
        TextKey::Pushable,
        TextKey::FreezeRotation,
        TextKey::ViewportSettings,
        TextKey::SectionSceneViewport,
        TextKey::ShowColliders,
        TextKey::Projection,
        TextKey::Perspective,
        TextKey::Orthographic,
        TextKey::FieldOfView,
        TextKey::OrthographicSize,
        TextKey::NearPlane,
        TextKey::FarPlane,
        TextKey::MainCamera,
        TextKey::NoActiveCamera,
        TextKey::Play,
        TextKey::StopPlay,
        TextKey::Playing,
        TextKey::NoActiveCameraForPlay,
        TextKey::Pause,
        TextKey::Resume,
        TextKey::Step,
        TextKey::NoEmbeddedTexture,
        TextKey::UseModelTexture,
        TextKey::LightColor,
        TextKey::LightIntensity,
        TextKey::ColorRed,
        TextKey::ColorGreen,
        TextKey::ColorBlue,
        TextKey::Reset,
        TextKey::ToolMove,
        TextKey::ToolRotate,
        TextKey::ToolScale,
        TextKey::UnnamedEntity,
        TextKey::HierarchySelectedHidden,
        TextKey::ToolScaleUnavailable,
        TextKey::FileMenu,
        TextKey::SaveScene,
        TextKey::OpenScene,
        TextKey::OpenProject,
        TextKey::NewProject,
        TextKey::ExportGame,
        TextKey::ExportTitle,
        TextKey::GameName,
        TextKey::OutputFolder,
        TextKey::Browse,
        TextKey::WindowMode,
        TextKey::WindowMode1280,
        TextKey::WindowMode1920,
        TextKey::WindowModeMaximized,
        TextKey::WindowModeFullscreen,
        TextKey::Export,
        TextKey::ExportCompiling,
        TextKey::ExportPackaging,
        TextKey::ExportDone,
        TextKey::ExportFailed,
        TextKey::Discard,
        TextKey::UnsavedChanges,
        TextKey::NewScene,
        TextKey::Rename,
        TextKey::Delete,
        TextKey::Cancel,
        TextKey::Search,
        TextKey::ViewGrid,
        TextKey::ViewList,
        TextKey::IconSize,
        TextKey::DropToImport,
        TextKey::ElementOne,
        TextKey::ElementMany,
        TextKey::SceneFileType,
        TextKey::ExportSummary,
        TextKey::ExportOpenSettings,
        TextKey::ExportScenes,
        TextKey::ExportPlatform,
        TextKey::ExportPlatformWindows,
        TextKey::ExportPlatformLinux,
        TextKey::ExportPlatformAndroid,
        TextKey::ExportComingSoon,
        TextKey::ExportModePacked,
        TextKey::ExportModeOpenFolder,
        TextKey::ExportZpakFile,
        TextKey::ExportEmbedIcon,
        TextKey::WorldRoot,
        TextKey::TransformSpaceLocal,
        TextKey::TransformSpaceGlobal,
        TextKey::Parental,
        TextKey::ClearParentInverse,
        TextKey::ColorPicker,
        TextKey::Hex,
        TextKey::Copy,
        TextKey::ComponentScript,
        TextKey::NoScript,
        TextKey::ScriptPath,
        TextKey::CreateScript,
        TextKey::ScriptName,
        TextKey::Create,
        TextKey::Reload,
        TextKey::ScriptVariables,
        TextKey::MoveUp,
        TextKey::MoveDown,
        TextKey::ScriptNoProject,
        TextKey::Edit,
        TextKey::Line,
        TextKey::Column,
        TextKey::Save,
        TextKey::Saved,
        TextKey::Close,
        TextKey::Preferences,
        TextKey::Language,
        TextKey::LanguageEnglish,
        TextKey::LanguageSpanish,
        TextKey::LightType,
        TextKey::PointLight,
        TextKey::SpotLight,
        TextKey::AreaLight,
        TextKey::LightRange,
        TextKey::LightInnerAngle,
        TextKey::LightOuterAngle,
        TextKey::LightAreaSize,
        TextKey::ShowLogicalEntities,
        TextKey::ShowLighting,
        TextKey::ChangeName,
        TextKey::Console,
        TextKey::ConsoleLogs,
        TextKey::ConsoleTerminal,
        TextKey::ConsoleFilterAll,
        TextKey::ConsoleFilterWarnings,
        TextKey::ConsoleFilterErrors,
        TextKey::ConsoleFilterInfo,
        TextKey::ConsoleSearchPlaceholder,
        TextKey::ConsoleClear,
        TextKey::ConsoleCopyAll,
        TextKey::ConsoleNoLogs,
        TextKey::ConsoleOpenInEditor,
        TextKey::ConsoleErrorSingular,
        TextKey::ConsoleErrorPlural,
        TextKey::ConsoleWarningSingular,
        TextKey::ConsoleWarningPlural,
        TextKey::ConsoleLuaRuntime,
        TextKey::TerminalTitle,
        TextKey::TerminalWelcome,
        TextKey::TerminalPlaceholder,
        TextKey::TerminalPromptPrefix,
        TextKey::TerminalHelpHint,
        TextKey::TerminalClearOutput,
        TextKey::TerminalCopyOutput,
        TextKey::TerminalOptions,
        TextKey::SettingsTitle,
        TextKey::SettingsGameName,
        TextKey::SettingsWindowTitle,
        TextKey::SettingsIconPath,
        TextKey::SettingsWindowMode,
        TextKey::SettingsWindowModeWindowed,
        TextKey::SettingsWindowModeMaximized,
        TextKey::SettingsWindowModeBorderlessFullscreen,
        TextKey::SettingsWindowModeFullscreen,
        TextKey::SettingsResolution,
        TextKey::SettingsResolutionWidth,
        TextKey::SettingsResolutionHeight,
        TextKey::SettingsStartScene,
        TextKey::SettingsBrowseIcon,
        TextKey::FirstSceneDefault,
        TextKey::NoneOption,
        TextKey::OpenFolder,
        TextKey::WindowsIconFilter,
        TextKey::IconReady,
        TextKey::IconNotFound,
        TextKey::ConsoleBadgeInfo,
        TextKey::ConsoleBadgeWarn,
        TextKey::ConsoleBadgeError,
        TextKey::TerminalCommandEmpty,
        TextKey::TerminalUnknownCommand,
        TextKey::TerminalUsageSubcommand,
        TextKey::TerminalUsageCreate,
        TextKey::TerminalNameRequiresValue,
        TextKey::TerminalPositionRequiresXyz,
        TextKey::TerminalRotationRequiresXyz,
        TextKey::TerminalScaleRequiresXyz,
        TextKey::TerminalInvalidCoordinate,
        TextKey::TerminalUnknownFlag,
        TextKey::TerminalUsageMove,
        TextKey::TerminalUsageRotate,
        TextKey::TerminalUsageScale,
        TextKey::TerminalUsageDelete,
        TextKey::TerminalUnknownSubcommand,
        TextKey::TerminalChangedDirectory,
        TextKey::TerminalDirectoryNotFound,
        TextKey::TerminalSpawnFailed,
        TextKey::DefaultGameName,
        TextKey::ExportZpakError,
        TextKey::ExportRuntimeMissing,
        TextKey::ExportCreateFailed,
        TextKey::ExportCopyRuntimeFailed,
        TextKey::ExportReadManifestFailed,
        TextKey::ExportWriteManifestFailed,
        TextKey::ExportCreateZpakFailed,
        TextKey::ExportSerializeConfigFailed,
        TextKey::ExportReadFileFailed,
        TextKey::ExportWriteConfigFailed,
        TextKey::ExportCopyFileFailed,
        TextKey::ExportFolderMissing,
        TextKey::ExportUnreadableEntry,
        TextKey::ExportCopyFailed,
        TextKey::ExportPathError,
        TextKey::ExportInvalidPath,
        TextKey::ExportCargoSpawnFailed,
        TextKey::ExportCargoBuildFailed,
        TextKey::ExportCargoFailed,
    ];
}

/// Versión visible del motor a partir de la versión de Cargo.
///
/// Cargo exige `mayor.menor.parche` (con pre-release opcional), pero el
/// producto se anuncia sin el parche cuando es 0: `"0.9.0-beta"` se muestra
/// como `"0.9-beta"` y `"1.0.0"` como `"1.0"`.
pub fn display_version(version: &str) -> String {
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let core = core.strip_suffix(".0").unwrap_or(core);
    match pre {
        Some(pre) => format!("{core}-{pre}"),
        None => core.to_string(),
    }
}

impl TextKey {
    /// Clave por el nombre de su variante (el que se guarda en la UI, p. ej.
    /// `"Hierarchy"`). `None` si no existe.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| format!("{key:?}") == name)
    }
}

/// Traductor mínimo: resuelve [`TextKey`] a texto según el [`Locale`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct I18n {
    locale: Locale,
}

impl I18n {
    pub fn new(locale: Locale) -> Self {
        Self { locale }
    }

    /// Inglés, el idioma nativo (equivale a [`I18n::default`]).
    pub fn english() -> Self {
        Self::new(Locale::English)
    }

    /// Español.
    pub fn spanish() -> Self {
        Self::new(Locale::Spanish)
    }

    pub fn portuguese() -> Self {
        Self::new(Locale::Pt)
    }
    pub fn french() -> Self {
        Self::new(Locale::Fr)
    }
    pub fn italian() -> Self {
        Self::new(Locale::It)
    }
    pub fn german() -> Self {
        Self::new(Locale::De)
    }
    pub fn polish() -> Self {
        Self::new(Locale::Pl)
    }

    /// Ruso.
    pub fn russian() -> Self {
        Self::new(Locale::Ru)
    }

    /// Japonés.
    pub fn japanese() -> Self {
        Self::new(Locale::Ja)
    }

    /// Chino simplificado.
    pub fn chinese_simplified() -> Self {
        Self::new(Locale::ZhHans)
    }

    /// Chino tradicional.
    pub fn chinese_traditional() -> Self {
        Self::new(Locale::ZhHant)
    }

    /// Coreano.
    pub fn korean() -> Self {
        Self::new(Locale::Ko)
    }

    pub fn locale(self) -> Locale {
        self.locale
    }

    /// Texto de `key` en el idioma actual.
    pub fn t(self, key: TextKey) -> &'static str {
        match self.locale {
            Locale::English => english(key),
            Locale::Spanish => spanish(key),
            Locale::Pt => portuguese(key),
            Locale::Fr => french(key),
            Locale::It => italian(key),
            Locale::De => german(key),
            Locale::Pl => polish(key),
            Locale::Ru => russian(key),
            Locale::Ja => japanese(key),
            Locale::ZhHans => chinese_simplified(key),
            Locale::ZhHant => chinese_traditional(key),
            Locale::Ko => korean(key),
        }
    }

    /// Texto de una clave por su nombre (`"Hierarchy"`), si existe.
    pub fn t_key_name(self, name: &str) -> Option<&'static str> {
        TextKey::from_name(name).map(|key| self.t(key))
    }

    /// Texto de `key` sustituyendo los marcadores `{nombre}` de `args`.
    pub fn format(self, key: TextKey, args: &[(&str, &str)]) -> String {
        let mut text = self.t(key).to_string();
        for (name, value) in args {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }

    /// Texto visible de una UI: `text_key` si resuelve, si no `text`.
    pub fn resolve_text(self, text: &str, text_key: &str) -> String {
        if text_key.is_empty() {
            return text.to_string();
        }
        self.t_key_name(text_key).unwrap_or(text).to_string()
    }
}

fn spanish(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "GameDitor",
        TextKey::Hierarchy => "Jerarquía",
        TextKey::Explorer => "Explorador",
        TextKey::Components => "Componentes",
        TextKey::Viewport => "Viewport",
        TextKey::ExplorerPlaceholder => "Sin archivos todavía",
        TextKey::NoSelection => "Nada seleccionado",
        TextKey::DemoPlane => "Plano",
        TextKey::DemoCube => "Cubo 1",
        TextKey::DemoCubeSecond => "Cubo 2",
        TextKey::PrimitiveCube => "Cubo",
        TextKey::DemoSphere => "Esfera",
        TextKey::DemoCapsule => "Cápsula",
        TextKey::DemoEmpty => "Entidad vacía",
        TextKey::DemoFolder => "Carpeta",
        TextKey::FolderNoComponents => "Carpeta de organización: no admite componentes",
        TextKey::DemoCamera => "Cámara",
        TextKey::DemoLight => "Luz direccional",
        TextKey::DemoLightSecondary => "Contraluz",
        TextKey::DemoParent => "Padre",
        TextKey::DemoChild => "Hijo",
        TextKey::DeleteEntity => "Eliminar",
        TextKey::DuplicateEntity => "Duplicar",
        TextKey::FolderColor => "Color de carpeta",
        TextKey::FolderColorDefault => "Predeterminado",
        TextKey::FolderColorRed => "Rojo",
        TextKey::FolderColorOrange => "Naranja",
        TextKey::FolderColorYellow => "Amarillo",
        TextKey::FolderColorGreen => "Verde",
        TextKey::FolderColorCyan => "Cian",
        TextKey::FolderColorBlue => "Azul",
        TextKey::FolderColorPurple => "Morado",
        TextKey::FolderColorPink => "Rosa",
        TextKey::FolderColorGray => "Gris",
        TextKey::ChannelR => "R",
        TextKey::ChannelG => "G",
        TextKey::ChannelB => "B",
        TextKey::HexField => "HEX",
        TextKey::ShadowCasting => "Proyecta sombra",
        TextKey::Position => "Posición",
        TextKey::AxisX => "X",
        TextKey::AxisY => "Y",
        TextKey::AxisZ => "Z",
        TextKey::Rotation => "Rotación",
        TextKey::Scale => "Escala",
        TextKey::ComponentTransform => "Transform",
        TextKey::ComponentMesh => "Malla",
        TextKey::ComponentMaterial => "Material",
        TextKey::Unassigned => "Ninguno",
        TextKey::ComponentLight => "Luz",
        TextKey::ComponentTexture => "Textura",
        TextKey::TextureWrapMode => "Modo de mapeo",
        TextKey::TextureTiling => "Repetición",
        TextKey::TextureOffset => "Desplazamiento",
        TextKey::TextureUvRotation => "Rotación UV",
        TextKey::TextureWrapRepeat => "Repetir",
        TextKey::TextureWrapClamp => "Fijar",
        TextKey::ComponentCamera => "Cámara",
        TextKey::ComponentCollider => "Collider",
        TextKey::ComponentPhysics => "Physics",
        TextKey::ComponentUi => "UI",
        TextKey::ComponentTransform2D => "Transform 2D",
        TextKey::UiPresence => "Presencia",
        TextKey::ShowUi => "Mostrar UI",
        TextKey::ShowEditorUi => "UI Editor",
        TextKey::ShowGameUi => "UI Juego",
        TextKey::ShowInViewport => "Mostrar en Viewport",
        TextKey::UiPresenceIncidental => "Incidental",
        TextKey::UiPresenceDiegetic => "Diegética",
        TextKey::UiLayer => "Capa",
        TextKey::UiSize => "Tamaño",
        TextKey::UiPlane => "Plano",
        TextKey::UiPlaneXy => "XY",
        TextKey::UiPlaneXz => "XZ",
        TextKey::UiPlaneZy => "ZY",
        TextKey::UiWidth => "Ancho",
        TextKey::UiHeight => "Alto",
        TextKey::DemoUi => "Entidad UI",
        TextKey::IncompatibleSpatial => {
            "No se pueden mezclar componentes 2D (UI) con 3D en la misma entidad"
        }
        TextKey::ColliderShape => "Forma",
        TextKey::ShapeBox => "Caja",
        TextKey::ShapeSphere => "Esfera",
        TextKey::ShapeCapsule => "Cápsula",
        TextKey::ShapeMesh => "Malla",
        TextKey::ShapePlane => "Plano",
        TextKey::ColliderTransform => "Transformación local",
        TextKey::ColliderOffset => "Desplazamiento",
        TextKey::Friction => "Fricción",
        TextKey::Restitution => "Rebote",
        TextKey::ContactOffset => "Margen de contacto",
        TextKey::IsTrigger => "Es disparador",
        TextKey::BodyType => "Tipo de cuerpo",
        TextKey::BodyDynamic => "Dinámico",
        TextKey::BodyStatic => "Estático",
        TextKey::BodyKinematic => "Cinemático",
        TextKey::Mass => "Masa",
        TextKey::UseGravity => "Usar gravedad",
        TextKey::Pushable => "Es empujable",
        TextKey::FreezeRotation => "Bloquear rotación",
        TextKey::ViewportSettings => "Ajustes del Viewport",
        TextKey::SectionSceneViewport => "Escena / Viewport",
        TextKey::ShowColliders => "Mostrar colisiones",
        TextKey::Projection => "Proyección",
        TextKey::Perspective => "Perspectiva",
        TextKey::Orthographic => "Ortográfica",
        TextKey::FieldOfView => "Campo de visión",
        TextKey::OrthographicSize => "Tamaño ortográfico",
        TextKey::NearPlane => "Plano cercano",
        TextKey::FarPlane => "Plano lejano",
        TextKey::MainCamera => "Principal",
        TextKey::NoActiveCamera => "No hay ninguna cámara activa en la escena",
        TextKey::Play => "Reproducir",
        TextKey::StopPlay => "Detener",
        TextKey::Playing => "En ejecución",
        TextKey::NoActiveCameraForPlay => {
            "Necesitas una cámara activa con Transform para iniciar el Modo Play"
        }
        TextKey::Pause => "Pausar",
        TextKey::Resume => "Reanudar",
        TextKey::Step => "Avanzar un paso",
        TextKey::NoEmbeddedTexture => "El modelo no tiene textura embebida",
        TextKey::UseModelTexture => "Usar textura del modelo",
        TextKey::LightColor => "Color",
        TextKey::LightIntensity => "Intensidad",
        TextKey::ColorRed => "R",
        TextKey::ColorGreen => "G",
        TextKey::ColorBlue => "B",
        TextKey::Reset => "Restablecer",
        TextKey::ToolMove => "Mover",
        TextKey::ToolRotate => "Rotar",
        TextKey::ToolScale => "Escalar",
        TextKey::UnnamedEntity => "Sin nombre",
        TextKey::HierarchySelectedHidden => "Contiene la selección",
        TextKey::ToolScaleUnavailable => "Escalar no aplica a este tipo de entidad",
        TextKey::FileMenu => "Archivo",
        TextKey::SaveScene => "Guardar",
        TextKey::OpenScene => "Abrir",
        TextKey::OpenProject => "Abrir proyecto…",
        TextKey::NewProject => "Nuevo proyecto…",
        TextKey::ExportGame => "Exportar…",
        TextKey::ExportTitle => "Exportar juego",
        TextKey::GameName => "Nombre del juego",
        TextKey::OutputFolder => "Carpeta de salida",
        TextKey::Browse => "Elegir…",
        TextKey::WindowMode => "Modo de ventana",
        TextKey::WindowMode1280 => "Ventana (1280×720)",
        TextKey::WindowMode1920 => "Ventana (1920×1080)",
        TextKey::WindowModeMaximized => "Maximizada",
        TextKey::WindowModeFullscreen => "Pantalla completa",
        TextKey::Export => "Exportar",
        TextKey::ExportCompiling => "Compilando el runtime en release…",
        TextKey::ExportPackaging => "Empaquetando el juego…",
        TextKey::ExportDone => "Juego exportado",
        TextKey::ExportFailed => "No se pudo exportar",
        TextKey::Discard => "Descartar",
        TextKey::UnsavedChanges => "Hay cambios sin guardar",
        TextKey::NewScene => "Nueva escena",
        TextKey::Rename => "Renombrar",
        TextKey::Delete => "Eliminar",
        TextKey::Cancel => "Cancelar",
        TextKey::Search => "Buscar…",
        TextKey::ViewGrid => "Cuadrícula",
        TextKey::ViewList => "Lista",
        TextKey::IconSize => "Tamaño de iconos",
        TextKey::DropToImport => "Soltar para importar aquí",
        TextKey::ElementOne => "elemento",
        TextKey::ElementMany => "elementos",
        TextKey::SceneFileType => "Escena GameNgine",
        TextKey::ExportSummary => "Resumen de configuración (zen.config)",
        TextKey::ExportOpenSettings => "Abrir configuración del juego",
        TextKey::ExportScenes => "Escenas a incluir en la build",
        TextKey::ExportPlatform => "Plataforma de destino",
        TextKey::ExportPlatformWindows => "Windows x64",
        TextKey::ExportPlatformLinux => "Linux",
        TextKey::ExportPlatformAndroid => "Android",
        TextKey::ExportComingSoon => "Próximamente",
        TextKey::ExportModePacked => "Empaquetado binario (game.zpak)",
        TextKey::ExportModeOpenFolder => "Carpeta abierta (depuración/mods)",
        TextKey::ExportZpakFile => "Archivo empaquetado",
        TextKey::ExportEmbedIcon => "Incrustar icono .ico en el ejecutable",
        TextKey::WorldRoot => "Mundo",
        TextKey::TransformSpaceLocal => "Local",
        TextKey::TransformSpaceGlobal => "Global",
        TextKey::Parental => "Parental",
        TextKey::ClearParentInverse => "Limpiar matriz inversa",
        TextKey::ColorPicker => "Selector de color",
        TextKey::Hex => "HEX",
        TextKey::Copy => "Copiar",
        TextKey::ComponentScript => "Script",
        TextKey::NoScript => "Sin script",
        TextKey::ScriptPath => "Archivo",
        TextKey::CreateScript => "Crear script",
        TextKey::ScriptName => "Nombre del script",
        TextKey::Create => "Crear",
        TextKey::Reload => "Recargar",
        TextKey::ScriptVariables => "Variables públicas",
        TextKey::MoveUp => "Subir",
        TextKey::MoveDown => "Bajar",
        TextKey::ScriptNoProject => "Abre un proyecto para crear scripts",
        TextKey::Edit => "Editar",
        TextKey::Line => "Lín",
        TextKey::Column => "Col",
        TextKey::Save => "Guardar",
        TextKey::Saved => "Guardado",
        TextKey::Close => "Cerrar",
        TextKey::Preferences => "Preferencias",
        TextKey::Language => "Idioma",
        TextKey::LanguageEnglish => "Inglés",
        TextKey::LanguageSpanish => "Español",
        TextKey::LightType => "Tipo",
        TextKey::PointLight => "Luz de punto",
        TextKey::SpotLight => "Luz focal",
        TextKey::AreaLight => "Luz de cuadrado",
        TextKey::LightRange => "Alcance",
        TextKey::LightInnerAngle => "Ángulo interior",
        TextKey::LightOuterAngle => "Ángulo exterior",
        TextKey::LightAreaSize => "Tamaño",
        TextKey::ShowLogicalEntities => "Mostrar entidades lógicas",
        TextKey::ShowLighting => "Mostrar iluminación",
        TextKey::ChangeName => "Cambiar nombre",
        TextKey::Console => "Consola",
        TextKey::ConsoleLogs => "Errores / Logs",
        TextKey::ConsoleTerminal => "Terminal",
        TextKey::ConsoleFilterAll => "Todos",
        TextKey::ConsoleFilterWarnings => "Avisos",
        TextKey::ConsoleFilterErrors => "Errores",
        TextKey::ConsoleFilterInfo => "Información",
        TextKey::ConsoleSearchPlaceholder => "Filtrar logs...",
        TextKey::ConsoleClear => "Limpiar",
        TextKey::ConsoleCopyAll => "Copiar todo",
        TextKey::ConsoleNoLogs => "Sin registros para mostrar",
        TextKey::ConsoleOpenInEditor => "Abrir en el editor",
        TextKey::ConsoleErrorSingular => "error",
        TextKey::ConsoleErrorPlural => "errores",
        TextKey::ConsoleWarningSingular => "advertencia",
        TextKey::ConsoleWarningPlural => "advertencias",
        TextKey::ConsoleLuaRuntime => "Lua 5.4 runtime",
        TextKey::TerminalTitle => "Terminal",
        TextKey::TerminalWelcome => {
            "Bienvenido a la terminal del SO. Escribe `zenith help` para ver las órdenes disponibles."
        }
        TextKey::TerminalPlaceholder => "Escribe una orden...",
        TextKey::TerminalPromptPrefix => ">",
        TextKey::TerminalHelpHint => "zenith help",
        TextKey::TerminalClearOutput => "Limpiar salida",
        TextKey::TerminalCopyOutput => "Copiar salida",
        TextKey::TerminalOptions => "Opciones / ruta actual",
        TextKey::SettingsTitle => "Configuración del juego",
        TextKey::SettingsGameName => "Nombre del juego / .exe",
        TextKey::SettingsWindowTitle => "Título de la ventana",
        TextKey::SettingsIconPath => "Ruta del icono .ico",
        TextKey::SettingsWindowMode => "Modo de ventana",
        TextKey::SettingsWindowModeWindowed => "Ventana",
        TextKey::SettingsWindowModeMaximized => "Maximizada",
        TextKey::SettingsWindowModeBorderlessFullscreen => "Pantalla completa sin bordes",
        TextKey::SettingsWindowModeFullscreen => "Pantalla completa",
        TextKey::SettingsResolution => "Resolución inicial",
        TextKey::SettingsResolutionWidth => "Ancho",
        TextKey::SettingsResolutionHeight => "Alto",
        TextKey::SettingsStartScene => "Escena de arranque",
        TextKey::SettingsBrowseIcon => "Examinar…",
        TextKey::FirstSceneDefault => "(primera escena)",
        TextKey::NoneOption => "(ninguno)",
        TextKey::OpenFolder => "Abrir carpeta",
        TextKey::WindowsIconFilter => "Icono Windows",
        TextKey::IconReady => "✓ icon.ico listo",
        TextKey::IconNotFound => "icono no encontrado",
        TextKey::ConsoleBadgeInfo => "INFO",
        TextKey::ConsoleBadgeWarn => "AVISO",
        TextKey::ConsoleBadgeError => "ERROR",
        TextKey::TerminalCommandEmpty => "comando vacío",
        TextKey::TerminalUnknownCommand => "comando desconocido: {command}",
        TextKey::TerminalUsageSubcommand => "uso: zenith <subcomando>",
        TextKey::TerminalUsageCreate => "uso: zenith create <tipo>",
        TextKey::TerminalNameRequiresValue => "--name requiere valor",
        TextKey::TerminalPositionRequiresXyz => "--position requiere x y z",
        TextKey::TerminalRotationRequiresXyz => "--rotation requiere x y z",
        TextKey::TerminalScaleRequiresXyz => "--scale requiere x y z",
        TextKey::TerminalInvalidCoordinate => "{axis} inválido",
        TextKey::TerminalUnknownFlag => "flag desconocido: {flag}",
        TextKey::TerminalUsageMove => "uso: zenith move <entidad> <x> <y> <z>",
        TextKey::TerminalUsageRotate => "uso: zenith rotate <entidad> <x> <y> <z>",
        TextKey::TerminalUsageScale => "uso: zenith scale <entidad> <x> <y> <z>",
        TextKey::TerminalUsageDelete => "uso: zenith delete <entidad>",
        TextKey::TerminalUnknownSubcommand => "subcomando desconocido: {subcommand}",
        TextKey::TerminalChangedDirectory => "(cd -> {path})",
        TextKey::TerminalDirectoryNotFound => "cd: no existe el directorio: {path}",
        TextKey::TerminalSpawnFailed => "no se pudo iniciar el proceso: {error}",
        TextKey::DefaultGameName => "Juego",
        TextKey::ExportZpakError => "error zpak: {error}",
        TextKey::ExportRuntimeMissing => {
            "no existe el ejecutable del runtime: {path} (compila en release)"
        }
        TextKey::ExportCreateFailed => "no se pudo crear {path}: {error}",
        TextKey::ExportCopyRuntimeFailed => "no se pudo copiar runtime: {error}",
        TextKey::ExportReadManifestFailed => "no se pudo leer manifiesto: {error}",
        TextKey::ExportWriteManifestFailed => "no se pudo escribir manifiesto: {error}",
        TextKey::ExportCreateZpakFailed => "no se pudo crear game.zpak: {error}",
        TextKey::ExportSerializeConfigFailed => "no se pudo serializar zen.config: {error}",
        TextKey::ExportReadFileFailed => "no se pudo leer {path}: {error}",
        TextKey::ExportWriteConfigFailed => "no se pudo escribir zen.config: {error}",
        TextKey::ExportCopyFileFailed => "no se pudo copiar {path}: {error}",
        TextKey::ExportFolderMissing => "no existe la carpeta {path}",
        TextKey::ExportUnreadableEntry => "entrada ilegible: {error}",
        TextKey::ExportCopyFailed => "no se pudo copiar: {error}",
        TextKey::ExportPathError => "{path}: {error}",
        TextKey::ExportInvalidPath => "ruta inválida: {error}",
        TextKey::ExportCargoSpawnFailed => "no se pudo ejecutar cargo: {error}",
        TextKey::ExportCargoBuildFailed => "cargo build --release: {error}",
        TextKey::ExportCargoFailed => "cargo: {error}",
    }
}

fn portuguese(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "GameDitor",
        TextKey::Hierarchy => "Hierarquia",
        TextKey::Explorer => "Explorador",
        TextKey::Components => "Componentes",
        TextKey::Viewport => "Visualização",
        TextKey::ExplorerPlaceholder => "Sem arquivos ainda",
        TextKey::NoSelection => "Nada selecionado",
        TextKey::DemoPlane => "Plano",
        TextKey::DemoCube => "Cubo 1",
        TextKey::DemoCubeSecond => "Cubo 2",
        TextKey::PrimitiveCube => "Cubo",
        TextKey::DemoSphere => "Esfera",
        TextKey::DemoCapsule => "Cápsula",
        TextKey::DemoEmpty => "Entidade vazia",
        TextKey::DemoFolder => "Pasta",
        TextKey::FolderNoComponents => "Pasta de organização: não aceita componentes",
        TextKey::DemoCamera => "Câmera",
        TextKey::DemoLight => "Luz direcional",
        TextKey::DemoLightSecondary => "Contraluz",
        TextKey::DemoParent => "Pai",
        TextKey::DemoChild => "Filho",
        TextKey::DeleteEntity => "Excluir",
        TextKey::DuplicateEntity => "Duplicar",
        TextKey::FolderColor => "Cor da pasta",
        TextKey::FolderColorDefault => "Padrão",
        TextKey::FolderColorRed => "Vermelho",
        TextKey::FolderColorOrange => "Laranja",
        TextKey::FolderColorYellow => "Amarelo",
        TextKey::FolderColorGreen => "Verde",
        TextKey::FolderColorCyan => "Ciano",
        TextKey::FolderColorBlue => "Azul",
        TextKey::FolderColorPurple => "Roxo",
        TextKey::FolderColorPink => "Rosa",
        TextKey::FolderColorGray => "Cinza",
        TextKey::ChannelR => "R",
        TextKey::ChannelG => "G",
        TextKey::ChannelB => "B",
        TextKey::HexField => "HEX",
        TextKey::ShadowCasting => "Projeta sombra",
        TextKey::Position => "Posição",
        TextKey::AxisX => "X",
        TextKey::AxisY => "Y",
        TextKey::AxisZ => "Z",
        TextKey::Rotation => "Rotação",
        TextKey::Scale => "Escala",
        TextKey::ComponentTransform => "Transform",
        TextKey::ComponentMesh => "Malha",
        TextKey::ComponentMaterial => "Material",
        TextKey::Unassigned => "Nenhum",
        TextKey::ComponentLight => "Luz",
        TextKey::ComponentTexture => "Textura",
        TextKey::TextureWrapMode => "Modo de mapeamento",
        TextKey::TextureTiling => "Repetição",
        TextKey::TextureOffset => "Deslocamento",
        TextKey::TextureUvRotation => "Rotação UV",
        TextKey::TextureWrapRepeat => "Repetir",
        TextKey::TextureWrapClamp => "Fixar",
        TextKey::ComponentCamera => "Câmera",
        TextKey::ComponentCollider => "Colisor",
        TextKey::ComponentPhysics => "Física",
        TextKey::ComponentUi => "UI",
        TextKey::ComponentTransform2D => "Transform 2D",
        TextKey::UiPresence => "Presença",
        TextKey::ShowUi => "Mostrar UI",
        TextKey::ShowEditorUi => "UI do Editor",
        TextKey::ShowGameUi => "UI do Jogo",
        TextKey::ShowInViewport => "Mostrar na Visualização",
        TextKey::UiPresenceIncidental => "Incidental",
        TextKey::UiPresenceDiegetic => "Diegética",
        TextKey::UiLayer => "Camada",
        TextKey::UiSize => "Tamanho",
        TextKey::UiPlane => "Plano",
        TextKey::UiPlaneXy => "XY",
        TextKey::UiPlaneXz => "XZ",
        TextKey::UiPlaneZy => "ZY",
        TextKey::UiWidth => "Largura",
        TextKey::UiHeight => "Altura",
        TextKey::DemoUi => "Entidade UI",
        TextKey::IncompatibleSpatial => {
            "Componentes 2D (UI) e 3D não podem ser misturados na mesma entidade"
        }
        TextKey::ColliderShape => "Forma",
        TextKey::ShapeBox => "Caixa",
        TextKey::ShapeSphere => "Esfera",
        TextKey::ShapeCapsule => "Cápsula",
        TextKey::ShapeMesh => "Malha",
        TextKey::ShapePlane => "Plano",
        TextKey::ColliderTransform => "Transformação local",
        TextKey::ColliderOffset => "Deslocamento",
        TextKey::Friction => "Atrito",
        TextKey::Restitution => "Restituição",
        TextKey::ContactOffset => "Margem de contato",
        TextKey::IsTrigger => "É gatilho",
        TextKey::BodyType => "Tipo de corpo",
        TextKey::BodyDynamic => "Dinâmico",
        TextKey::BodyStatic => "Estático",
        TextKey::BodyKinematic => "Cinemático",
        TextKey::Mass => "Massa",
        TextKey::UseGravity => "Usar gravidade",
        TextKey::Pushable => "Empurrável",
        TextKey::FreezeRotation => "Congelar rotação",
        TextKey::ViewportSettings => "Configurações da Visualização",
        TextKey::SectionSceneViewport => "Cena / Visualização",
        TextKey::ShowColliders => "Mostrar colisores",
        TextKey::Projection => "Projeção",
        TextKey::Perspective => "Perspectiva",
        TextKey::Orthographic => "Ortográfica",
        TextKey::FieldOfView => "Campo de visão",
        TextKey::OrthographicSize => "Tamanho ortográfico",
        TextKey::NearPlane => "Plano próximo",
        TextKey::FarPlane => "Plano distante",
        TextKey::MainCamera => "Principal",
        TextKey::NoActiveCamera => "Não há nenhuma câmera ativa na cena",
        TextKey::Play => "Reproduzir",
        TextKey::StopPlay => "Parar",
        TextKey::Playing => "Em execução",
        TextKey::NoActiveCameraForPlay => {
            "É necessária uma câmera ativa com Transform para iniciar o Modo Play"
        }
        TextKey::Pause => "Pausar",
        TextKey::Resume => "Retomar",
        TextKey::Step => "Avançar um passo",
        TextKey::NoEmbeddedTexture => "O modelo não tem textura embutida",
        TextKey::UseModelTexture => "Usar textura do modelo",
        TextKey::LightColor => "Cor",
        TextKey::LightIntensity => "Intensidade",
        TextKey::ColorRed => "R",
        TextKey::ColorGreen => "G",
        TextKey::ColorBlue => "B",
        TextKey::Reset => "Redefinir",
        TextKey::ToolMove => "Mover",
        TextKey::ToolRotate => "Rotacionar",
        TextKey::ToolScale => "Escalar",
        TextKey::UnnamedEntity => "Sem nome",
        TextKey::HierarchySelectedHidden => "Contém a seleção",
        TextKey::ToolScaleUnavailable => "Escalar não se aplica a este tipo de entidade",
        TextKey::FileMenu => "Arquivo",
        TextKey::SaveScene => "Salvar",
        TextKey::OpenScene => "Abrir",
        TextKey::OpenProject => "Abrir projeto…",
        TextKey::NewProject => "Novo projeto…",
        TextKey::ExportGame => "Exportar…",
        TextKey::ExportTitle => "Exportar jogo",
        TextKey::GameName => "Nome do jogo",
        TextKey::OutputFolder => "Pasta de saída",
        TextKey::Browse => "Escolher…",
        TextKey::WindowMode => "Modo de janela",
        TextKey::WindowMode1280 => "Janela (1280×720)",
        TextKey::WindowMode1920 => "Janela (1920×1080)",
        TextKey::WindowModeMaximized => "Maximizada",
        TextKey::WindowModeFullscreen => "Tela cheia",
        TextKey::Export => "Exportar",
        TextKey::ExportCompiling => "Compilando o runtime em release…",
        TextKey::ExportPackaging => "Empacotando o jogo…",
        TextKey::ExportDone => "Jogo exportado",
        TextKey::ExportFailed => "Falha na exportação",
        TextKey::Discard => "Descartar",
        TextKey::UnsavedChanges => "Há alterações não salvas",
        TextKey::NewScene => "Nova cena",
        TextKey::Rename => "Renomear",
        TextKey::Delete => "Excluir",
        TextKey::Cancel => "Cancelar",
        TextKey::Search => "Pesquisar…",
        TextKey::ViewGrid => "Grade",
        TextKey::ViewList => "Lista",
        TextKey::IconSize => "Tamanho dos ícones",
        TextKey::DropToImport => "Solte para importar aqui",
        TextKey::ElementOne => "elemento",
        TextKey::ElementMany => "elementos",
        TextKey::SceneFileType => "Cena GameNgine",
        TextKey::ExportSummary => "Resumo da configuração (zen.config)",
        TextKey::ExportOpenSettings => "Abrir configurações do jogo",
        TextKey::ExportScenes => "Cenas a incluir na build",
        TextKey::ExportPlatform => "Plataforma de destino",
        TextKey::ExportPlatformWindows => "Windows x64",
        TextKey::ExportPlatformLinux => "Linux",
        TextKey::ExportPlatformAndroid => "Android",
        TextKey::ExportComingSoon => "Em breve",
        TextKey::ExportModePacked => "Pacote binário (game.zpak)",
        TextKey::ExportModeOpenFolder => "Pasta aberta (depuração/mods)",
        TextKey::ExportZpakFile => "Arquivo empacotado",
        TextKey::ExportEmbedIcon => "Incorporar .ico no executável",
        TextKey::WorldRoot => "Mundo",
        TextKey::TransformSpaceLocal => "Local",
        TextKey::TransformSpaceGlobal => "Global",
        TextKey::Parental => "Parental",
        TextKey::ClearParentInverse => "Limpar matriz inversa",
        TextKey::ColorPicker => "Seletor de cor",
        TextKey::Hex => "HEX",
        TextKey::Copy => "Copiar",
        TextKey::ComponentScript => "Script",
        TextKey::NoScript => "Sem script",
        TextKey::ScriptPath => "Arquivo",
        TextKey::CreateScript => "Criar script",
        TextKey::ScriptName => "Nome do script",
        TextKey::Create => "Criar",
        TextKey::Reload => "Recarregar",
        TextKey::ScriptVariables => "Variáveis públicas",
        TextKey::MoveUp => "Mover para cima",
        TextKey::MoveDown => "Mover para baixo",
        TextKey::ScriptNoProject => "Abra um projeto para criar scripts",
        TextKey::Edit => "Editar",
        TextKey::Line => "Lin",
        TextKey::Column => "Col",
        TextKey::Save => "Salvar",
        TextKey::Saved => "Salvo",
        TextKey::Close => "Fechar",
        TextKey::Preferences => "Preferências",
        TextKey::Language => "Idioma",
        TextKey::LanguageEnglish => "Inglês",
        TextKey::LanguageSpanish => "Espanhol",
        TextKey::LightType => "Tipo",
        TextKey::PointLight => "Luz pontual",
        TextKey::SpotLight => "Luz focal",
        TextKey::AreaLight => "Luz quadrada",
        TextKey::LightRange => "Alcance",
        TextKey::LightInnerAngle => "Ângulo interno",
        TextKey::LightOuterAngle => "Ângulo externo",
        TextKey::LightAreaSize => "Tamanho",
        TextKey::ShowLogicalEntities => "Mostrar entidades lógicas",
        TextKey::ShowLighting => "Mostrar iluminação",
        TextKey::ChangeName => "Alterar nome",
        TextKey::Console => "Consola",
        TextKey::ConsoleLogs => "Erros / Logs",
        TextKey::ConsoleTerminal => "Terminal",
        TextKey::ConsoleFilterAll => "Todos",
        TextKey::ConsoleFilterWarnings => "Avisos",
        TextKey::ConsoleFilterErrors => "Erros",
        TextKey::ConsoleFilterInfo => "Informações",
        TextKey::ConsoleSearchPlaceholder => "Filtrar logs...",
        TextKey::ConsoleClear => "Limpar",
        TextKey::ConsoleCopyAll => "Copiar tudo",
        TextKey::ConsoleNoLogs => "Sem registros para mostrar",
        TextKey::ConsoleOpenInEditor => "Abrir no editor",
        TextKey::ConsoleErrorSingular => "erro",
        TextKey::ConsoleErrorPlural => "erros",
        TextKey::ConsoleWarningSingular => "aviso",
        TextKey::ConsoleWarningPlural => "avisos",
        TextKey::ConsoleLuaRuntime => "Lua 5.4 runtime",
        TextKey::TerminalTitle => "Terminal",
        TextKey::TerminalWelcome => {
            "Bem-vindo ao terminal do SO. Digite `zenith help` para ver os comandos disponíveis."
        }
        TextKey::TerminalPlaceholder => "Digite um comando...",
        TextKey::TerminalPromptPrefix => ">",
        TextKey::TerminalHelpHint => "zenith help",
        TextKey::TerminalClearOutput => "Limpar saída",
        TextKey::TerminalCopyOutput => "Copiar saída",
        TextKey::TerminalOptions => "Opções / caminho atual",
        TextKey::SettingsTitle => "Configurações do jogo",
        TextKey::SettingsGameName => "Nome do jogo / .exe",
        TextKey::SettingsWindowTitle => "Título da janela",
        TextKey::SettingsIconPath => "Caminho do ícone (.ico)",
        TextKey::SettingsWindowMode => "Modo de janela",
        TextKey::SettingsWindowModeWindowed => "Janela",
        TextKey::SettingsWindowModeMaximized => "Maximizada",
        TextKey::SettingsWindowModeBorderlessFullscreen => "Tela cheia sem bordas",
        TextKey::SettingsWindowModeFullscreen => "Tela cheia",
        TextKey::SettingsResolution => "Resolução inicial",
        TextKey::SettingsResolutionWidth => "Largura",
        TextKey::SettingsResolutionHeight => "Altura",
        TextKey::SettingsStartScene => "Cena inicial",
        TextKey::SettingsBrowseIcon => "Procurar…",
        TextKey::FirstSceneDefault => "(primeira cena)",
        TextKey::NoneOption => "(nenhum)",
        TextKey::OpenFolder => "Abrir pasta",
        TextKey::WindowsIconFilter => "Ícone do Windows",
        TextKey::IconReady => "✓ icon.ico pronto",
        TextKey::IconNotFound => "ícone não encontrado",
        TextKey::ConsoleBadgeInfo => "INFO",
        TextKey::ConsoleBadgeWarn => "AVISO",
        TextKey::ConsoleBadgeError => "ERRO",
        TextKey::TerminalCommandEmpty => "comando vazio",
        TextKey::TerminalUnknownCommand => "comando desconhecido: {command}",
        TextKey::TerminalUsageSubcommand => "uso: zenith <subcomando>",
        TextKey::TerminalUsageCreate => "uso: zenith create <tipo>",
        TextKey::TerminalNameRequiresValue => "--name requer um valor",
        TextKey::TerminalPositionRequiresXyz => "--position requer x y z",
        TextKey::TerminalRotationRequiresXyz => "--rotation requer x y z",
        TextKey::TerminalScaleRequiresXyz => "--scale requer x y z",
        TextKey::TerminalInvalidCoordinate => "{axis} inválido",
        TextKey::TerminalUnknownFlag => "opção desconhecida: {flag}",
        TextKey::TerminalUsageMove => "uso: zenith move <entidade> <x> <y> <z>",
        TextKey::TerminalUsageRotate => "uso: zenith rotate <entidade> <x> <y> <z>",
        TextKey::TerminalUsageScale => "uso: zenith scale <entidade> <x> <y> <z>",
        TextKey::TerminalUsageDelete => "uso: zenith delete <entidade>",
        TextKey::TerminalUnknownSubcommand => "subcomando desconhecido: {subcommand}",
        TextKey::TerminalChangedDirectory => "(cd -> {path})",
        TextKey::TerminalDirectoryNotFound => "cd: diretório não existe: {path}",
        TextKey::TerminalSpawnFailed => "falha ao iniciar o processo: {error}",
        TextKey::DefaultGameName => "Jogo",
        TextKey::ExportZpakError => "erro zpak: {error}",
        TextKey::ExportRuntimeMissing => {
            "executável do runtime não encontrado: {path} (compile em release)"
        }
        TextKey::ExportCreateFailed => "não foi possível criar {path}: {error}",
        TextKey::ExportCopyRuntimeFailed => "não foi possível copiar o runtime: {error}",
        TextKey::ExportReadManifestFailed => "não foi possível ler o manifesto: {error}",
        TextKey::ExportWriteManifestFailed => "não foi possível gravar o manifesto: {error}",
        TextKey::ExportCreateZpakFailed => "não foi possível criar game.zpak: {error}",
        TextKey::ExportSerializeConfigFailed => "não foi possível serializar zen.config: {error}",
        TextKey::ExportReadFileFailed => "não foi possível ler {path}: {error}",
        TextKey::ExportWriteConfigFailed => "não foi possível gravar zen.config: {error}",
        TextKey::ExportCopyFileFailed => "não foi possível copiar {path}: {error}",
        TextKey::ExportFolderMissing => "a pasta não existe: {path}",
        TextKey::ExportUnreadableEntry => "entrada ilegível: {error}",
        TextKey::ExportCopyFailed => "não foi possível copiar: {error}",
        TextKey::ExportPathError => "{path}: {error}",
        TextKey::ExportInvalidPath => "caminho inválido: {error}",
        TextKey::ExportCargoSpawnFailed => "não foi possível executar cargo: {error}",
        TextKey::ExportCargoBuildFailed => "cargo build --release falhou: {error}",
        TextKey::ExportCargoFailed => "erro do cargo: {error}",
    }
}
fn french(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "GameDitor",
        TextKey::Hierarchy => "Hiérarchie",
        TextKey::Explorer => "Explorateur",
        TextKey::Components => "Composants",
        TextKey::Viewport => "Vue",
        TextKey::ExplorerPlaceholder => "Aucun fichier pour l'instant",
        TextKey::NoSelection => "Aucune sélection",
        TextKey::DemoPlane => "Plan",
        TextKey::DemoCube => "Cube nº 1",
        TextKey::DemoCubeSecond => "Cube nº 2",
        TextKey::PrimitiveCube => "Cube de base",
        TextKey::DemoSphere => "Sphère",
        TextKey::DemoCapsule => "Capsule arrondie",
        TextKey::DemoEmpty => "Entité vide",
        TextKey::DemoFolder => "Dossier",
        TextKey::FolderNoComponents => "Dossier d'organisation : n'accepte pas de composants",
        TextKey::DemoCamera => "Caméra",
        TextKey::DemoLight => "Lumière directionnelle",
        TextKey::DemoLightSecondary => "Contre-jour",
        TextKey::DemoParent => "Objet parent",
        TextKey::DemoChild => "Enfant",
        TextKey::DeleteEntity => "Supprimer",
        TextKey::DuplicateEntity => "Dupliquer",
        TextKey::FolderColor => "Couleur du dossier",
        TextKey::FolderColorDefault => "Par défaut",
        TextKey::FolderColorRed => "Rouge",
        TextKey::FolderColorOrange => "Orangé",
        TextKey::FolderColorYellow => "Jaune",
        TextKey::FolderColorGreen => "Vert",
        TextKey::FolderColorCyan => "Turquoise",
        TextKey::FolderColorBlue => "Bleu",
        TextKey::FolderColorPurple => "Violet",
        TextKey::FolderColorPink => "Rose",
        TextKey::FolderColorGray => "Gris",
        TextKey::ChannelR => "R",
        TextKey::ChannelG => "G",
        TextKey::ChannelB => "B",
        TextKey::HexField => "HEX",
        TextKey::ShadowCasting => "Projette une ombre",
        TextKey::Position => "Emplacement",
        TextKey::AxisX => "X",
        TextKey::AxisY => "Y",
        TextKey::AxisZ => "Z",
        TextKey::Rotation => "Orientation",
        TextKey::Scale => "Échelle",
        TextKey::ComponentTransform => "Transformation",
        TextKey::ComponentMesh => "Maillage",
        TextKey::ComponentMaterial => "Matériau",
        TextKey::Unassigned => "Aucun",
        TextKey::ComponentLight => "Lumière",
        TextKey::ComponentTexture => "Texture 2D",
        TextKey::TextureWrapMode => "Mode d'enroulement",
        TextKey::TextureTiling => "Répétition",
        TextKey::TextureOffset => "Décalage",
        TextKey::TextureUvRotation => "Rotation UV",
        TextKey::TextureWrapRepeat => "Répéter",
        TextKey::TextureWrapClamp => "Bloquer",
        TextKey::ComponentCamera => "Caméra",
        TextKey::ComponentCollider => "Collisionneur",
        TextKey::ComponentPhysics => "Physique",
        TextKey::ComponentUi => "UI",
        TextKey::ComponentTransform2D => "Transformation 2D",
        TextKey::UiPresence => "Présence",
        TextKey::ShowUi => "Afficher l'UI",
        TextKey::ShowEditorUi => "UI de l'éditeur",
        TextKey::ShowGameUi => "UI du jeu",
        TextKey::ShowInViewport => "Afficher dans la vue",
        TextKey::UiPresenceIncidental => "Incidentelle",
        TextKey::UiPresenceDiegetic => "Diégétique",
        TextKey::UiLayer => "Calque",
        TextKey::UiSize => "Taille",
        TextKey::UiPlane => "Plan",
        TextKey::UiPlaneXy => "XY",
        TextKey::UiPlaneXz => "XZ",
        TextKey::UiPlaneZy => "ZY",
        TextKey::UiWidth => "Largeur",
        TextKey::UiHeight => "Hauteur",
        TextKey::DemoUi => "Entité UI",
        TextKey::IncompatibleSpatial => {
            "Les composants 2D (UI) et 3D ne peuvent pas être mélangés dans la même entité"
        }
        TextKey::ColliderShape => "Forme",
        TextKey::ShapeBox => "Boîte",
        TextKey::ShapeSphere => "Sphère",
        TextKey::ShapeCapsule => "Forme capsule",
        TextKey::ShapeMesh => "Maillage",
        TextKey::ShapePlane => "Plan",
        TextKey::ColliderTransform => "Transformation locale",
        TextKey::ColliderOffset => "Décalage",
        TextKey::Friction => "Frottement",
        TextKey::Restitution => "Rebond",
        TextKey::ContactOffset => "Marge de contact",
        TextKey::IsTrigger => "Est un déclencheur",
        TextKey::BodyType => "Type de corps",
        TextKey::BodyDynamic => "Dynamique",
        TextKey::BodyStatic => "Statique",
        TextKey::BodyKinematic => "Cinématique",
        TextKey::Mass => "Masse",
        TextKey::UseGravity => "Utiliser la gravité",
        TextKey::Pushable => "Poussable",
        TextKey::FreezeRotation => "Figer la rotation",
        TextKey::ViewportSettings => "Paramètres de la vue",
        TextKey::SectionSceneViewport => "Scène / Vue",
        TextKey::ShowColliders => "Afficher les collisionneurs",
        TextKey::Projection => "Mode de projection",
        TextKey::Perspective => "Projection perspective",
        TextKey::Orthographic => "Orthographique",
        TextKey::FieldOfView => "Champ de vision",
        TextKey::OrthographicSize => "Taille orthographique",
        TextKey::NearPlane => "Plan rapproché",
        TextKey::FarPlane => "Plan éloigné",
        TextKey::MainCamera => "Principale",
        TextKey::NoActiveCamera => "Aucune caméra active dans la scène",
        TextKey::Play => "Jouer",
        TextKey::StopPlay => "Arrêter",
        TextKey::Playing => "En cours",
        TextKey::NoActiveCameraForPlay => {
            "Vous avez besoin d'une caméra active avec un Transform pour démarrer le mode Play"
        }
        TextKey::Pause => "Mettre en pause",
        TextKey::Resume => "Reprendre",
        TextKey::Step => "Avancer d'un pas",
        TextKey::NoEmbeddedTexture => "Le modèle n'a pas de texture intégrée",
        TextKey::UseModelTexture => "Utiliser la texture du modèle",
        TextKey::LightColor => "Couleur",
        TextKey::LightIntensity => "Intensité",
        TextKey::ColorRed => "R",
        TextKey::ColorGreen => "G",
        TextKey::ColorBlue => "B",
        TextKey::Reset => "Réinitialiser",
        TextKey::ToolMove => "Déplacer",
        TextKey::ToolRotate => "Tourner",
        TextKey::ToolScale => "Échelle",
        TextKey::UnnamedEntity => "Sans nom",
        TextKey::HierarchySelectedHidden => "Contient la sélection",
        TextKey::ToolScaleUnavailable => "La mise à l'échelle ne s'applique pas à ce type d'entité",
        TextKey::FileMenu => "Fichier",
        TextKey::SaveScene => "Enregistrer",
        TextKey::OpenScene => "Ouvrir",
        TextKey::OpenProject => "Ouvrir un projet…",
        TextKey::NewProject => "Nouveau projet…",
        TextKey::ExportGame => "Exporter…",
        TextKey::ExportTitle => "Exporter le jeu",
        TextKey::GameName => "Nom du jeu",
        TextKey::OutputFolder => "Dossier de sortie",
        TextKey::Browse => "Parcourir…",
        TextKey::WindowMode => "Mode de fenêtre",
        TextKey::WindowMode1280 => "Fenêtre (1280×720)",
        TextKey::WindowMode1920 => "Fenêtre (1920×1080)",
        TextKey::WindowModeMaximized => "Maximisée",
        TextKey::WindowModeFullscreen => "Plein écran",
        TextKey::Export => "Exporter",
        TextKey::ExportCompiling => "Compilation du runtime en release…",
        TextKey::ExportPackaging => "Empaquetage du jeu…",
        TextKey::ExportDone => "Jeu exporté",
        TextKey::ExportFailed => "Échec de l'exportation",
        TextKey::Discard => "Abandonner",
        TextKey::UnsavedChanges => "Modifications non enregistrées",
        TextKey::NewScene => "Nouvelle scène",
        TextKey::Rename => "Renommer",
        TextKey::Delete => "Supprimer",
        TextKey::Cancel => "Annuler",
        TextKey::Search => "Rechercher…",
        TextKey::ViewGrid => "Grille",
        TextKey::ViewList => "Vue liste",
        TextKey::IconSize => "Taille des icônes",
        TextKey::DropToImport => "Déposez pour importer ici",
        TextKey::ElementOne => "élément",
        TextKey::ElementMany => "éléments",
        TextKey::SceneFileType => "Scène GameNgine",
        TextKey::ExportSummary => "Résumé de la configuration (zen.config)",
        TextKey::ExportOpenSettings => "Ouvrir les paramètres du jeu",
        TextKey::ExportScenes => "Scènes à inclure dans la build",
        TextKey::ExportPlatform => "Plateforme cible",
        TextKey::ExportPlatformWindows => "Windows x64",
        TextKey::ExportPlatformLinux => "Linux",
        TextKey::ExportPlatformAndroid => "Android",
        TextKey::ExportComingSoon => "Bientôt disponible",
        TextKey::ExportModePacked => "Paquet binaire (game.zpak)",
        TextKey::ExportModeOpenFolder => "Dossier ouvert (débogage/mods)",
        TextKey::ExportZpakFile => "Fichier empaqueté",
        TextKey::ExportEmbedIcon => "Intégrer .ico dans l'exécutable",
        TextKey::WorldRoot => "Monde",
        TextKey::TransformSpaceLocal => "Local",
        TextKey::TransformSpaceGlobal => "Global",
        TextKey::Parental => "Parental",
        TextKey::ClearParentInverse => "Effacer la matrice inverse",
        TextKey::ColorPicker => "Sélecteur de couleur",
        TextKey::Hex => "HEX",
        TextKey::Copy => "Copier",
        TextKey::ComponentScript => "Script",
        TextKey::NoScript => "Aucun script",
        TextKey::ScriptPath => "Fichier",
        TextKey::CreateScript => "Créer un script",
        TextKey::ScriptName => "Nom du script",
        TextKey::Create => "Créer",
        TextKey::Reload => "Recharger",
        TextKey::ScriptVariables => "Variables publiques",
        TextKey::MoveUp => "Monter",
        TextKey::MoveDown => "Descendre",
        TextKey::ScriptNoProject => "Ouvrez un projet pour créer des scripts",
        TextKey::Edit => "Modifier",
        TextKey::Line => "Ligne",
        TextKey::Column => "Col",
        TextKey::Save => "Enregistrer",
        TextKey::Saved => "Enregistré",
        TextKey::Close => "Fermer",
        TextKey::Preferences => "Préférences",
        TextKey::Language => "Langue",
        TextKey::LanguageEnglish => "Anglais",
        TextKey::LanguageSpanish => "Espagnol",
        TextKey::LightType => "Type de lumière",
        TextKey::PointLight => "Lumière ponctuelle",
        TextKey::SpotLight => "Projecteur",
        TextKey::AreaLight => "Lumière carrée",
        TextKey::LightRange => "Portée",
        TextKey::LightInnerAngle => "Angle intérieur",
        TextKey::LightOuterAngle => "Angle extérieur",
        TextKey::LightAreaSize => "Taille",
        TextKey::ShowLogicalEntities => "Afficher les entités logiques",
        TextKey::ShowLighting => "Afficher l'éclairage",
        TextKey::ChangeName => "Changer le nom",
        TextKey::Console => "Console système",
        TextKey::ConsoleLogs => "Erreurs / Journaux",
        TextKey::ConsoleTerminal => "Terminal",
        TextKey::ConsoleFilterAll => "Tous",
        TextKey::ConsoleFilterWarnings => "Avertissements",
        TextKey::ConsoleFilterErrors => "Erreurs",
        TextKey::ConsoleFilterInfo => "Infos",
        TextKey::ConsoleSearchPlaceholder => "Filtrer les journaux...",
        TextKey::ConsoleClear => "Effacer",
        TextKey::ConsoleCopyAll => "Tout copier",
        TextKey::ConsoleNoLogs => "Aucun journal à afficher",
        TextKey::ConsoleOpenInEditor => "Ouvrir dans l'éditeur",
        TextKey::ConsoleErrorSingular => "erreur",
        TextKey::ConsoleErrorPlural => "erreurs",
        TextKey::ConsoleWarningSingular => "avertissement",
        TextKey::ConsoleWarningPlural => "avertissements",
        TextKey::ConsoleLuaRuntime => "Runtime Lua 5.4",
        TextKey::TerminalTitle => "Terminal",
        TextKey::TerminalWelcome => {
            "Bienvenue dans le terminal du système. Tapez `zenith help` pour voir les commandes disponibles."
        }
        TextKey::TerminalPlaceholder => "Saisissez une commande...",
        TextKey::TerminalPromptPrefix => ">",
        TextKey::TerminalHelpHint => "zenith help",
        TextKey::TerminalClearOutput => "Effacer la sortie",
        TextKey::TerminalCopyOutput => "Copier la sortie",
        TextKey::TerminalOptions => "Options / chemin actuel",
        TextKey::SettingsTitle => "Paramètres du jeu",
        TextKey::SettingsGameName => "Nom du jeu / .exe",
        TextKey::SettingsWindowTitle => "Titre de la fenêtre",
        TextKey::SettingsIconPath => "Chemin de l'icône (.ico)",
        TextKey::SettingsWindowMode => "Mode de fenêtre",
        TextKey::SettingsWindowModeWindowed => "Fenêtré",
        TextKey::SettingsWindowModeMaximized => "Maximisée",
        TextKey::SettingsWindowModeBorderlessFullscreen => "Plein écran sans bordures",
        TextKey::SettingsWindowModeFullscreen => "Plein écran",
        TextKey::SettingsResolution => "Résolution initiale",
        TextKey::SettingsResolutionWidth => "Largeur",
        TextKey::SettingsResolutionHeight => "Hauteur",
        TextKey::SettingsStartScene => "Scène de départ",
        TextKey::SettingsBrowseIcon => "Parcourir…",
        TextKey::FirstSceneDefault => "(première scène)",
        TextKey::NoneOption => "(aucun)",
        TextKey::OpenFolder => "Ouvrir le dossier",
        TextKey::WindowsIconFilter => "Icône Windows",
        TextKey::IconReady => "✓ icon.ico prêt",
        TextKey::IconNotFound => "icône introuvable",
        TextKey::ConsoleBadgeInfo => "INFO",
        TextKey::ConsoleBadgeWarn => "AVERT.",
        TextKey::ConsoleBadgeError => "ERREUR",
        TextKey::TerminalCommandEmpty => "commande vide",
        TextKey::TerminalUnknownCommand => "commande inconnue : {command}",
        TextKey::TerminalUsageSubcommand => "utilisation : zenith <sous-commande>",
        TextKey::TerminalUsageCreate => "utilisation : zenith create <type>",
        TextKey::TerminalNameRequiresValue => "--name nécessite une valeur",
        TextKey::TerminalPositionRequiresXyz => "--position nécessite x y z",
        TextKey::TerminalRotationRequiresXyz => "--rotation nécessite x y z",
        TextKey::TerminalScaleRequiresXyz => "--scale nécessite x y z",
        TextKey::TerminalInvalidCoordinate => "{axis} invalide",
        TextKey::TerminalUnknownFlag => "option inconnue : {flag}",
        TextKey::TerminalUsageMove => "utilisation : zenith move <entité> <x> <y> <z>",
        TextKey::TerminalUsageRotate => "utilisation : zenith rotate <entité> <x> <y> <z>",
        TextKey::TerminalUsageScale => "utilisation : zenith scale <entité> <x> <y> <z>",
        TextKey::TerminalUsageDelete => "utilisation : zenith delete <entité>",
        TextKey::TerminalUnknownSubcommand => "sous-commande inconnue : {subcommand}",
        TextKey::TerminalChangedDirectory => "(cd -> {path})",
        TextKey::TerminalDirectoryNotFound => "cd : répertoire introuvable : {path}",
        TextKey::TerminalSpawnFailed => "impossible de lancer le processus : {error}",
        TextKey::DefaultGameName => "Jeu",
        TextKey::ExportZpakError => "erreur zpak : {error}",
        TextKey::ExportRuntimeMissing => {
            "exécutable runtime introuvable : {path} (compiler en release)"
        }
        TextKey::ExportCreateFailed => "impossible de créer {path} : {error}",
        TextKey::ExportCopyRuntimeFailed => "impossible de copier le runtime : {error}",
        TextKey::ExportReadManifestFailed => "impossible de lire le manifeste : {error}",
        TextKey::ExportWriteManifestFailed => "impossible d'écrire le manifeste : {error}",
        TextKey::ExportCreateZpakFailed => "impossible de créer game.zpak : {error}",
        TextKey::ExportSerializeConfigFailed => "impossible de sérialiser zen.config : {error}",
        TextKey::ExportReadFileFailed => "impossible de lire {path} : {error}",
        TextKey::ExportWriteConfigFailed => "impossible d'écrire zen.config : {error}",
        TextKey::ExportCopyFileFailed => "impossible de copier {path} : {error}",
        TextKey::ExportFolderMissing => "le dossier n'existe pas : {path}",
        TextKey::ExportUnreadableEntry => "entrée illisible : {error}",
        TextKey::ExportCopyFailed => "impossible de copier : {error}",
        TextKey::ExportPathError => "{path} : {error}",
        TextKey::ExportInvalidPath => "chemin invalide : {error}",
        TextKey::ExportCargoSpawnFailed => "impossible d'exécuter cargo : {error}",
        TextKey::ExportCargoBuildFailed => "échec de cargo build --release : {error}",
        TextKey::ExportCargoFailed => "erreur cargo : {error}",
    }
}
fn italian(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "GameDitor",
        TextKey::Hierarchy => "Gerarchia",
        TextKey::Explorer => "Esploratore",
        TextKey::Components => "Componenti",
        TextKey::Viewport => "Vista",
        TextKey::ExplorerPlaceholder => "Ancora nessun file",
        TextKey::NoSelection => "Nulla selezionato",
        TextKey::DemoPlane => "Piano",
        TextKey::DemoCube => "Cubo 1",
        TextKey::DemoCubeSecond => "Cubo 2",
        TextKey::PrimitiveCube => "Cubo",
        TextKey::DemoSphere => "Sfera",
        TextKey::DemoCapsule => "Capsula",
        TextKey::DemoEmpty => "Entità vuota",
        TextKey::DemoFolder => "Cartella",
        TextKey::FolderNoComponents => "Cartella di organizzazione: non accetta componenti",
        TextKey::DemoCamera => "Telecamera",
        TextKey::DemoLight => "Luce direzionale",
        TextKey::DemoLightSecondary => "Controluce",
        TextKey::DemoParent => "Genitore",
        TextKey::DemoChild => "Figlio",
        TextKey::DeleteEntity => "Elimina",
        TextKey::DuplicateEntity => "Duplica",
        TextKey::FolderColor => "Colore cartella",
        TextKey::FolderColorDefault => "Predefinito",
        TextKey::FolderColorRed => "Rosso",
        TextKey::FolderColorOrange => "Arancione",
        TextKey::FolderColorYellow => "Giallo",
        TextKey::FolderColorGreen => "Verde",
        TextKey::FolderColorCyan => "Ciano",
        TextKey::FolderColorBlue => "Blu",
        TextKey::FolderColorPurple => "Viola",
        TextKey::FolderColorPink => "Rosa",
        TextKey::FolderColorGray => "Grigio",
        TextKey::ChannelR => "R",
        TextKey::ChannelG => "G",
        TextKey::ChannelB => "B",
        TextKey::HexField => "HEX",
        TextKey::ShadowCasting => "Proietta ombra",
        TextKey::Position => "Posizione",
        TextKey::AxisX => "X",
        TextKey::AxisY => "Y",
        TextKey::AxisZ => "Z",
        TextKey::Rotation => "Rotazione",
        TextKey::Scale => "Scala",
        TextKey::ComponentTransform => "Trasformazione",
        TextKey::ComponentMesh => "Maglia",
        TextKey::ComponentMaterial => "Materiale",
        TextKey::Unassigned => "Nessuno",
        TextKey::ComponentLight => "Luce",
        TextKey::ComponentTexture => "Texture 2D",
        TextKey::TextureWrapMode => "Modalità di avvolgimento",
        TextKey::TextureTiling => "Ripetizione",
        TextKey::TextureOffset => "Spostamento",
        TextKey::TextureUvRotation => "Rotazione UV",
        TextKey::TextureWrapRepeat => "Ripeti",
        TextKey::TextureWrapClamp => "Fissa",
        TextKey::ComponentCamera => "Telecamera",
        TextKey::ComponentCollider => "Collisore",
        TextKey::ComponentPhysics => "Fisica",
        TextKey::ComponentUi => "UI",
        TextKey::ComponentTransform2D => "Trasformazione 2D",
        TextKey::UiPresence => "Presenza",
        TextKey::ShowUi => "Mostra UI",
        TextKey::ShowEditorUi => "UI dell'editor",
        TextKey::ShowGameUi => "UI di gioco",
        TextKey::ShowInViewport => "Mostra nella vista",
        TextKey::UiPresenceIncidental => "Incidentale",
        TextKey::UiPresenceDiegetic => "Diegetica",
        TextKey::UiLayer => "Livello",
        TextKey::UiSize => "Dimensione",
        TextKey::UiPlane => "Piano",
        TextKey::UiPlaneXy => "XY",
        TextKey::UiPlaneXz => "XZ",
        TextKey::UiPlaneZy => "ZY",
        TextKey::UiWidth => "Larghezza",
        TextKey::UiHeight => "Altezza",
        TextKey::DemoUi => "Entità UI",
        TextKey::IncompatibleSpatial => {
            "I componenti 2D (UI) e 3D non possono essere combinati nella stessa entità"
        }
        TextKey::ColliderShape => "Forma",
        TextKey::ShapeBox => "Scatola",
        TextKey::ShapeSphere => "Sfera",
        TextKey::ShapeCapsule => "Capsula",
        TextKey::ShapeMesh => "Maglia",
        TextKey::ShapePlane => "Piano",
        TextKey::ColliderTransform => "Trasformazione locale",
        TextKey::ColliderOffset => "Spostamento",
        TextKey::Friction => "Attrito",
        TextKey::Restitution => "Rimbalzo",
        TextKey::ContactOffset => "Margine di contatto",
        TextKey::IsTrigger => "È un attivatore",
        TextKey::BodyType => "Tipo di corpo",
        TextKey::BodyDynamic => "Dinamico",
        TextKey::BodyStatic => "Statico",
        TextKey::BodyKinematic => "Cinematico",
        TextKey::Mass => "Massa",
        TextKey::UseGravity => "Usa gravità",
        TextKey::Pushable => "Spingibile",
        TextKey::FreezeRotation => "Blocca rotazione",
        TextKey::ViewportSettings => "Impostazioni della vista",
        TextKey::SectionSceneViewport => "Scena / Vista",
        TextKey::ShowColliders => "Mostra collisori",
        TextKey::Projection => "Proiezione",
        TextKey::Perspective => "Prospettiva",
        TextKey::Orthographic => "Ortografica",
        TextKey::FieldOfView => "Campo visivo",
        TextKey::OrthographicSize => "Dimensione ortografica",
        TextKey::NearPlane => "Piano vicino",
        TextKey::FarPlane => "Piano lontano",
        TextKey::MainCamera => "Principale",
        TextKey::NoActiveCamera => "Nessuna telecamera attiva nella scena",
        TextKey::Play => "Riproduci",
        TextKey::StopPlay => "Interrompi",
        TextKey::Playing => "In esecuzione",
        TextKey::NoActiveCameraForPlay => {
            "Serve una telecamera attiva con Transform per avviare la modalità Play"
        }
        TextKey::Pause => "Pausa",
        TextKey::Resume => "Riprendi",
        TextKey::Step => "Avanza di un passo",
        TextKey::NoEmbeddedTexture => "Il modello non ha una texture incorporata",
        TextKey::UseModelTexture => "Usa texture del modello",
        TextKey::LightColor => "Colore",
        TextKey::LightIntensity => "Intensità",
        TextKey::ColorRed => "R",
        TextKey::ColorGreen => "G",
        TextKey::ColorBlue => "B",
        TextKey::Reset => "Reimposta",
        TextKey::ToolMove => "Sposta",
        TextKey::ToolRotate => "Ruota",
        TextKey::ToolScale => "Ridimensiona",
        TextKey::UnnamedEntity => "Senza nome",
        TextKey::HierarchySelectedHidden => "Contiene la selezione",
        TextKey::ToolScaleUnavailable => "La scala non si applica a questo tipo di entità",
        TextKey::FileMenu => "Archivio",
        TextKey::SaveScene => "Salva",
        TextKey::OpenScene => "Apri",
        TextKey::OpenProject => "Apri progetto…",
        TextKey::NewProject => "Nuovo progetto…",
        TextKey::ExportGame => "Esporta…",
        TextKey::ExportTitle => "Esporta gioco",
        TextKey::GameName => "Nome del gioco",
        TextKey::OutputFolder => "Cartella di output",
        TextKey::Browse => "Sfoglia…",
        TextKey::WindowMode => "Modalità finestra",
        TextKey::WindowMode1280 => "Finestra (1280×720)",
        TextKey::WindowMode1920 => "Finestra (1920×1080)",
        TextKey::WindowModeMaximized => "Massimizzata",
        TextKey::WindowModeFullscreen => "Schermo intero",
        TextKey::Export => "Esporta",
        TextKey::ExportCompiling => "Compilazione del runtime in release…",
        TextKey::ExportPackaging => "Impacchettamento del gioco…",
        TextKey::ExportDone => "Gioco esportato",
        TextKey::ExportFailed => "Esportazione non riuscita",
        TextKey::Discard => "Scarta",
        TextKey::UnsavedChanges => "Ci sono modifiche non salvate",
        TextKey::NewScene => "Nuova scena",
        TextKey::Rename => "Rinomina",
        TextKey::Delete => "Elimina",
        TextKey::Cancel => "Annulla",
        TextKey::Search => "Cerca…",
        TextKey::ViewGrid => "Griglia",
        TextKey::ViewList => "Elenco",
        TextKey::IconSize => "Dimensione icone",
        TextKey::DropToImport => "Rilascia per importare qui",
        TextKey::ElementOne => "elemento",
        TextKey::ElementMany => "elementi",
        TextKey::SceneFileType => "Scena GameNgine",
        TextKey::ExportSummary => "Riepilogo configurazione (zen.config)",
        TextKey::ExportOpenSettings => "Apri impostazioni gioco",
        TextKey::ExportScenes => "Scene da includere nella build",
        TextKey::ExportPlatform => "Piattaforma di destinazione",
        TextKey::ExportPlatformWindows => "Windows x64",
        TextKey::ExportPlatformLinux => "Linux",
        TextKey::ExportPlatformAndroid => "Android",
        TextKey::ExportComingSoon => "Prossimamente",
        TextKey::ExportModePacked => "Pacchetto binario (game.zpak)",
        TextKey::ExportModeOpenFolder => "Cartella aperta (debug/mod)",
        TextKey::ExportZpakFile => "File pacchetto",
        TextKey::ExportEmbedIcon => "Incorpora .ico nell'eseguibile",
        TextKey::WorldRoot => "Mondo",
        TextKey::TransformSpaceLocal => "Locale",
        TextKey::TransformSpaceGlobal => "Globale",
        TextKey::Parental => "Parentale",
        TextKey::ClearParentInverse => "Cancella matrice inversa",
        TextKey::ColorPicker => "Selettore colore",
        TextKey::Hex => "HEX",
        TextKey::Copy => "Copia",
        TextKey::ComponentScript => "Script",
        TextKey::NoScript => "Nessuno script",
        TextKey::ScriptPath => "File .lua",
        TextKey::CreateScript => "Crea script",
        TextKey::ScriptName => "Nome script",
        TextKey::Create => "Crea",
        TextKey::Reload => "Ricarica",
        TextKey::ScriptVariables => "Variabili pubbliche",
        TextKey::MoveUp => "Sposta su",
        TextKey::MoveDown => "Sposta giù",
        TextKey::ScriptNoProject => "Apri un progetto per creare script",
        TextKey::Edit => "Modifica",
        TextKey::Line => "Riga",
        TextKey::Column => "Col",
        TextKey::Save => "Salva",
        TextKey::Saved => "Salvato",
        TextKey::Close => "Chiudi",
        TextKey::Preferences => "Preferenze",
        TextKey::Language => "Lingua",
        TextKey::LanguageEnglish => "Inglese",
        TextKey::LanguageSpanish => "Spagnolo",
        TextKey::LightType => "Tipo",
        TextKey::PointLight => "Luce puntiforme",
        TextKey::SpotLight => "Faretto",
        TextKey::AreaLight => "Luce quadrata",
        TextKey::LightRange => "Portata",
        TextKey::LightInnerAngle => "Angolo interno",
        TextKey::LightOuterAngle => "Angolo esterno",
        TextKey::LightAreaSize => "Dimensione",
        TextKey::ShowLogicalEntities => "Mostra entità logiche",
        TextKey::ShowLighting => "Mostra illuminazione",
        TextKey::ChangeName => "Cambia nome",
        TextKey::Console => "Console di sistema",
        TextKey::ConsoleLogs => "Errori / Log",
        TextKey::ConsoleTerminal => "Terminale",
        TextKey::ConsoleFilterAll => "Tutti",
        TextKey::ConsoleFilterWarnings => "Avvisi",
        TextKey::ConsoleFilterErrors => "Errori",
        TextKey::ConsoleFilterInfo => "Informazioni",
        TextKey::ConsoleSearchPlaceholder => "Filtra log...",
        TextKey::ConsoleClear => "Pulisci",
        TextKey::ConsoleCopyAll => "Copia tutto",
        TextKey::ConsoleNoLogs => "Nessun log da mostrare",
        TextKey::ConsoleOpenInEditor => "Apri nell'editor",
        TextKey::ConsoleErrorSingular => "errore",
        TextKey::ConsoleErrorPlural => "errori",
        TextKey::ConsoleWarningSingular => "avviso",
        TextKey::ConsoleWarningPlural => "avvisi",
        TextKey::ConsoleLuaRuntime => "Runtime Lua 5.4",
        TextKey::TerminalTitle => "Terminale",
        TextKey::TerminalWelcome => {
            "Benvenuto nel terminale del sistema. Digita `zenith help` per vedere i comandi disponibili."
        }
        TextKey::TerminalPlaceholder => "Digita un comando...",
        TextKey::TerminalPromptPrefix => ">",
        TextKey::TerminalHelpHint => "zenith help",
        TextKey::TerminalClearOutput => "Pulisci output",
        TextKey::TerminalCopyOutput => "Copia output",
        TextKey::TerminalOptions => "Opzioni / percorso attuale",
        TextKey::SettingsTitle => "Impostazioni del gioco",
        TextKey::SettingsGameName => "Nome del gioco / .exe",
        TextKey::SettingsWindowTitle => "Titolo della finestra",
        TextKey::SettingsIconPath => "Percorso icona (.ico)",
        TextKey::SettingsWindowMode => "Modalità finestra",
        TextKey::SettingsWindowModeWindowed => "Finestra",
        TextKey::SettingsWindowModeMaximized => "Massimizzata",
        TextKey::SettingsWindowModeBorderlessFullscreen => "Schermo intero senza bordi",
        TextKey::SettingsWindowModeFullscreen => "Schermo intero",
        TextKey::SettingsResolution => "Risoluzione iniziale",
        TextKey::SettingsResolutionWidth => "Larghezza",
        TextKey::SettingsResolutionHeight => "Altezza",
        TextKey::SettingsStartScene => "Scena iniziale",
        TextKey::SettingsBrowseIcon => "Sfoglia…",
        TextKey::FirstSceneDefault => "(prima scena)",
        TextKey::NoneOption => "(nessuno)",
        TextKey::OpenFolder => "Apri cartella",
        TextKey::WindowsIconFilter => "Icona Windows",
        TextKey::IconReady => "✓ icon.ico pronto",
        TextKey::IconNotFound => "icona non trovata",
        TextKey::ConsoleBadgeInfo => "INFO",
        TextKey::ConsoleBadgeWarn => "AVVISO",
        TextKey::ConsoleBadgeError => "ERRORE",
        TextKey::TerminalCommandEmpty => "comando vuoto",
        TextKey::TerminalUnknownCommand => "comando sconosciuto: {command}",
        TextKey::TerminalUsageSubcommand => "uso: zenith <sottocomando>",
        TextKey::TerminalUsageCreate => "uso: zenith create <tipo>",
        TextKey::TerminalNameRequiresValue => "--name richiede un valore",
        TextKey::TerminalPositionRequiresXyz => "--position richiede x y z",
        TextKey::TerminalRotationRequiresXyz => "--rotation richiede x y z",
        TextKey::TerminalScaleRequiresXyz => "--scale richiede x y z",
        TextKey::TerminalInvalidCoordinate => "{axis} non valido",
        TextKey::TerminalUnknownFlag => "flag sconosciuto: {flag}",
        TextKey::TerminalUsageMove => "uso: zenith move <entità> <x> <y> <z>",
        TextKey::TerminalUsageRotate => "uso: zenith rotate <entità> <x> <y> <z>",
        TextKey::TerminalUsageScale => "uso: zenith scale <entità> <x> <y> <z>",
        TextKey::TerminalUsageDelete => "uso: zenith delete <entità>",
        TextKey::TerminalUnknownSubcommand => "sottocomando sconosciuto: {subcommand}",
        TextKey::TerminalChangedDirectory => "(cd -> {path})",
        TextKey::TerminalDirectoryNotFound => "cd: directory inesistente: {path}",
        TextKey::TerminalSpawnFailed => "impossibile avviare il processo: {error}",
        TextKey::DefaultGameName => "Gioco",
        TextKey::ExportZpakError => "errore zpak: {error}",
        TextKey::ExportRuntimeMissing => {
            "eseguibile del runtime non trovato: {path} (compila in release)"
        }
        TextKey::ExportCreateFailed => "impossibile creare {path}: {error}",
        TextKey::ExportCopyRuntimeFailed => "impossibile copiare il runtime: {error}",
        TextKey::ExportReadManifestFailed => "impossibile leggere il manifesto: {error}",
        TextKey::ExportWriteManifestFailed => "impossibile scrivere il manifesto: {error}",
        TextKey::ExportCreateZpakFailed => "impossibile creare game.zpak: {error}",
        TextKey::ExportSerializeConfigFailed => "impossibile serializzare zen.config: {error}",
        TextKey::ExportReadFileFailed => "impossibile leggere {path}: {error}",
        TextKey::ExportWriteConfigFailed => "impossibile scrivere zen.config: {error}",
        TextKey::ExportCopyFileFailed => "impossibile copiare {path}: {error}",
        TextKey::ExportFolderMissing => "la cartella non esiste: {path}",
        TextKey::ExportUnreadableEntry => "voce illeggibile: {error}",
        TextKey::ExportCopyFailed => "impossibile copiare: {error}",
        TextKey::ExportPathError => "{path}: {error}",
        TextKey::ExportInvalidPath => "percorso non valido: {error}",
        TextKey::ExportCargoSpawnFailed => "impossibile eseguire cargo: {error}",
        TextKey::ExportCargoBuildFailed => "cargo build --release non riuscito: {error}",
        TextKey::ExportCargoFailed => "errore cargo: {error}",
    }
}
fn german(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "GameDitor",
        TextKey::Hierarchy => "Hierarchie",
        TextKey::Explorer => "Datei-Explorer",
        TextKey::Components => "Komponenten",
        TextKey::Viewport => "Ansicht",
        TextKey::ExplorerPlaceholder => "Noch keine Dateien",
        TextKey::NoSelection => "Nichts ausgewählt",
        TextKey::DemoPlane => "Ebene",
        TextKey::DemoCube => "Würfel 1",
        TextKey::DemoCubeSecond => "Würfel 2",
        TextKey::PrimitiveCube => "Würfel",
        TextKey::DemoSphere => "Kugel",
        TextKey::DemoCapsule => "Kapsel",
        TextKey::DemoEmpty => "Leere Entität",
        TextKey::DemoFolder => "Ordner",
        TextKey::FolderNoComponents => "Organisationsordner: akzeptiert keine Komponenten",
        TextKey::DemoCamera => "Kamera",
        TextKey::DemoLight => "Gerichtetes Licht",
        TextKey::DemoLightSecondary => "Gegenlicht",
        TextKey::DemoParent => "Übergeordnet",
        TextKey::DemoChild => "Untergeordnet",
        TextKey::DeleteEntity => "Löschen",
        TextKey::DuplicateEntity => "Duplizieren",
        TextKey::FolderColor => "Ordnerfarbe",
        TextKey::FolderColorDefault => "Standard",
        TextKey::FolderColorRed => "Rot",
        TextKey::FolderColorOrange => "Orangeton",
        TextKey::FolderColorYellow => "Gelb",
        TextKey::FolderColorGreen => "Grün",
        TextKey::FolderColorCyan => "Zyan",
        TextKey::FolderColorBlue => "Blau",
        TextKey::FolderColorPurple => "Violett",
        TextKey::FolderColorPink => "Rosa",
        TextKey::FolderColorGray => "Grau",
        TextKey::ChannelR => "R",
        TextKey::ChannelG => "G",
        TextKey::ChannelB => "B",
        TextKey::HexField => "HEX",
        TextKey::ShadowCasting => "Wirft Schatten",
        TextKey::Position => "Lage",
        TextKey::AxisX => "X",
        TextKey::AxisY => "Y",
        TextKey::AxisZ => "Z",
        TextKey::Rotation => "Drehung",
        TextKey::Scale => "Skalierung",
        TextKey::ComponentTransform => "Transform",
        TextKey::ComponentMesh => "Netz",
        TextKey::ComponentMaterial => "Material",
        TextKey::Unassigned => "Keines",
        TextKey::ComponentLight => "Licht",
        TextKey::ComponentTexture => "Textur",
        TextKey::TextureWrapMode => "Umbruchmodus",
        TextKey::TextureTiling => "Kachelung",
        TextKey::TextureOffset => "Versatz",
        TextKey::TextureUvRotation => "UV-Drehung",
        TextKey::TextureWrapRepeat => "Wiederholen",
        TextKey::TextureWrapClamp => "Begrenzen",
        TextKey::ComponentCamera => "Kamera",
        TextKey::ComponentCollider => "Kollisionskörper",
        TextKey::ComponentPhysics => "Physik",
        TextKey::ComponentUi => "UI",
        TextKey::ComponentTransform2D => "Transform 2D",
        TextKey::UiPresence => "Präsenz",
        TextKey::ShowUi => "UI anzeigen",
        TextKey::ShowEditorUi => "Editor-UI",
        TextKey::ShowGameUi => "Spiel-UI",
        TextKey::ShowInViewport => "In Ansicht anzeigen",
        TextKey::UiPresenceIncidental => "Inzidentell",
        TextKey::UiPresenceDiegetic => "Diegetisch",
        TextKey::UiLayer => "Ebene",
        TextKey::UiSize => "Größe",
        TextKey::UiPlane => "Ebene",
        TextKey::UiPlaneXy => "XY",
        TextKey::UiPlaneXz => "XZ",
        TextKey::UiPlaneZy => "ZY",
        TextKey::UiWidth => "Breite",
        TextKey::UiHeight => "Höhe",
        TextKey::DemoUi => "UI-Entität",
        TextKey::IncompatibleSpatial => {
            "2D-(UI)- und 3D-Komponenten können nicht in derselben Entität gemischt werden"
        }
        TextKey::ColliderShape => "Form",
        TextKey::ShapeBox => "Quader",
        TextKey::ShapeSphere => "Kugel",
        TextKey::ShapeCapsule => "Kapsel",
        TextKey::ShapeMesh => "Netz",
        TextKey::ShapePlane => "Ebene",
        TextKey::ColliderTransform => "Lokale Transformation",
        TextKey::ColliderOffset => "Versatz",
        TextKey::Friction => "Reibung",
        TextKey::Restitution => "Rückprall",
        TextKey::ContactOffset => "Kontaktabstand",
        TextKey::IsTrigger => "Ist Auslöser",
        TextKey::BodyType => "Körpertyp",
        TextKey::BodyDynamic => "Dynamisch",
        TextKey::BodyStatic => "Statisch",
        TextKey::BodyKinematic => "Kinematisch",
        TextKey::Mass => "Masse",
        TextKey::UseGravity => "Schwerkraft verwenden",
        TextKey::Pushable => "Schiebbar",
        TextKey::FreezeRotation => "Rotation einfrieren",
        TextKey::ViewportSettings => "Ansichtseinstellungen",
        TextKey::SectionSceneViewport => "Szene / Ansicht",
        TextKey::ShowColliders => "Kollisionen anzeigen",
        TextKey::Projection => "Projektion",
        TextKey::Perspective => "Perspektive",
        TextKey::Orthographic => "Orthografisch",
        TextKey::FieldOfView => "Sichtfeld",
        TextKey::OrthographicSize => "Orthografische Größe",
        TextKey::NearPlane => "Nahe Ebene",
        TextKey::FarPlane => "Ferne Ebene",
        TextKey::MainCamera => "Haupt",
        TextKey::NoActiveCamera => "Keine aktive Kamera in der Szene",
        TextKey::Play => "Abspielen",
        TextKey::StopPlay => "Stopp",
        TextKey::Playing => "Läuft",
        TextKey::NoActiveCameraForPlay => {
            "Du benötigst eine aktive Kamera mit Transform, um den Play-Modus zu starten"
        }
        TextKey::Pause => "Pausieren",
        TextKey::Resume => "Fortsetzen",
        TextKey::Step => "Einen Schritt vor",
        TextKey::NoEmbeddedTexture => "Das Modell hat keine eingebettete Textur",
        TextKey::UseModelTexture => "Modelltextur verwenden",
        TextKey::LightColor => "Farbe",
        TextKey::LightIntensity => "Intensität",
        TextKey::ColorRed => "R",
        TextKey::ColorGreen => "G",
        TextKey::ColorBlue => "B",
        TextKey::Reset => "Zurücksetzen",
        TextKey::ToolMove => "Verschieben",
        TextKey::ToolRotate => "Drehen",
        TextKey::ToolScale => "Skalieren",
        TextKey::UnnamedEntity => "Unbenannt",
        TextKey::HierarchySelectedHidden => "Enthält die Auswahl",
        TextKey::ToolScaleUnavailable => "Skalieren gilt nicht für diesen Entitätstyp",
        TextKey::FileMenu => "Datei",
        TextKey::SaveScene => "Speichern",
        TextKey::OpenScene => "Öffnen",
        TextKey::OpenProject => "Projekt öffnen…",
        TextKey::NewProject => "Neues Projekt…",
        TextKey::ExportGame => "Exportieren…",
        TextKey::ExportTitle => "Spiel exportieren",
        TextKey::GameName => "Spielname",
        TextKey::OutputFolder => "Ausgabeordner",
        TextKey::Browse => "Durchsuchen…",
        TextKey::WindowMode => "Fenstermodus",
        TextKey::WindowMode1280 => "Fenster (1280×720)",
        TextKey::WindowMode1920 => "Fenster (1920×1080)",
        TextKey::WindowModeMaximized => "Maximiert",
        TextKey::WindowModeFullscreen => "Vollbild",
        TextKey::Export => "Exportieren",
        TextKey::ExportCompiling => "Runtime wird im Release-Modus kompiliert…",
        TextKey::ExportPackaging => "Spiel wird verpackt…",
        TextKey::ExportDone => "Spiel exportiert",
        TextKey::ExportFailed => "Export fehlgeschlagen",
        TextKey::Discard => "Verwerfen",
        TextKey::UnsavedChanges => "Es gibt ungespeicherte Änderungen",
        TextKey::NewScene => "Neue Szene",
        TextKey::Rename => "Umbenennen",
        TextKey::Delete => "Löschen",
        TextKey::Cancel => "Abbrechen",
        TextKey::Search => "Suchen…",
        TextKey::ViewGrid => "Raster",
        TextKey::ViewList => "Liste",
        TextKey::IconSize => "Symbolgröße",
        TextKey::DropToImport => "Zum Importieren hier ablegen",
        TextKey::ElementOne => "Element",
        TextKey::ElementMany => "Elemente",
        TextKey::SceneFileType => "GameNgine-Szene",
        TextKey::ExportSummary => "Konfigurationsübersicht (zen.config)",
        TextKey::ExportOpenSettings => "Spieleinstellungen öffnen",
        TextKey::ExportScenes => "Szenen für den Build",
        TextKey::ExportPlatform => "Zielplattform",
        TextKey::ExportPlatformWindows => "Windows x64",
        TextKey::ExportPlatformLinux => "Linux",
        TextKey::ExportPlatformAndroid => "Android",
        TextKey::ExportComingSoon => "Demnächst",
        TextKey::ExportModePacked => "Binärpaket (game.zpak)",
        TextKey::ExportModeOpenFolder => "Offener Ordner (Debug/Mods)",
        TextKey::ExportZpakFile => "Paketdatei",
        TextKey::ExportEmbedIcon => ".ico in die ausführbare Datei einbetten",
        TextKey::WorldRoot => "Welt",
        TextKey::TransformSpaceLocal => "Lokal",
        TextKey::TransformSpaceGlobal => "Global",
        TextKey::Parental => "Übergeordnet",
        TextKey::ClearParentInverse => "Inverse Matrix löschen",
        TextKey::ColorPicker => "Farbwähler",
        TextKey::Hex => "HEX",
        TextKey::Copy => "Kopieren",
        TextKey::ComponentScript => "Skript",
        TextKey::NoScript => "Kein Skript",
        TextKey::ScriptPath => "Datei",
        TextKey::CreateScript => "Skript erstellen",
        TextKey::ScriptName => "Skriptname",
        TextKey::Create => "Erstellen",
        TextKey::Reload => "Neu laden",
        TextKey::ScriptVariables => "Öffentliche Variablen",
        TextKey::MoveUp => "Nach oben",
        TextKey::MoveDown => "Nach unten",
        TextKey::ScriptNoProject => "Öffne ein Projekt, um Skripte zu erstellen",
        TextKey::Edit => "Bearbeiten",
        TextKey::Line => "Zeile",
        TextKey::Column => "Spalte",
        TextKey::Save => "Speichern",
        TextKey::Saved => "Gespeichert",
        TextKey::Close => "Schließen",
        TextKey::Preferences => "Einstellungen",
        TextKey::Language => "Sprache",
        TextKey::LanguageEnglish => "Englisch",
        TextKey::LanguageSpanish => "Spanisch",
        TextKey::LightType => "Typ",
        TextKey::PointLight => "Punktlicht",
        TextKey::SpotLight => "Spotlicht",
        TextKey::AreaLight => "Quadratlicht",
        TextKey::LightRange => "Reichweite",
        TextKey::LightInnerAngle => "Innenwinkel",
        TextKey::LightOuterAngle => "Außenwinkel",
        TextKey::LightAreaSize => "Größe",
        TextKey::ShowLogicalEntities => "Logische Entitäten anzeigen",
        TextKey::ShowLighting => "Beleuchtung anzeigen",
        TextKey::ChangeName => "Namen ändern",
        TextKey::Console => "Konsole",
        TextKey::ConsoleLogs => "Fehler / Protokolle",
        TextKey::ConsoleTerminal => "Terminal",
        TextKey::ConsoleFilterAll => "Alle",
        TextKey::ConsoleFilterWarnings => "Warnungen",
        TextKey::ConsoleFilterErrors => "Fehler",
        TextKey::ConsoleFilterInfo => "Informationen",
        TextKey::ConsoleSearchPlaceholder => "Protokolle filtern...",
        TextKey::ConsoleClear => "Leeren",
        TextKey::ConsoleCopyAll => "Alles kopieren",
        TextKey::ConsoleNoLogs => "Keine Protokolle vorhanden",
        TextKey::ConsoleOpenInEditor => "Im Editor öffnen",
        TextKey::ConsoleErrorSingular => "Fehler",
        TextKey::ConsoleErrorPlural => "Fehler",
        TextKey::ConsoleWarningSingular => "Warnung",
        TextKey::ConsoleWarningPlural => "Warnungen",
        TextKey::ConsoleLuaRuntime => "Lua-5.4-Runtime",
        TextKey::TerminalTitle => "Terminal",
        TextKey::TerminalWelcome => {
            "Willkommen im Systemterminal. Gib `zenith help` ein, um die verfügbaren Befehle zu sehen."
        }
        TextKey::TerminalPlaceholder => "Befehl eingeben...",
        TextKey::TerminalPromptPrefix => ">",
        TextKey::TerminalHelpHint => "zenith help",
        TextKey::TerminalClearOutput => "Ausgabe leeren",
        TextKey::TerminalCopyOutput => "Ausgabe kopieren",
        TextKey::TerminalOptions => "Optionen / aktueller Pfad",
        TextKey::SettingsTitle => "Spieleinstellungen",
        TextKey::SettingsGameName => "Spielname / .exe",
        TextKey::SettingsWindowTitle => "Fenstertitel",
        TextKey::SettingsIconPath => "Symbolpfad (.ico)",
        TextKey::SettingsWindowMode => "Fenstermodus",
        TextKey::SettingsWindowModeWindowed => "Fenster",
        TextKey::SettingsWindowModeMaximized => "Maximiert",
        TextKey::SettingsWindowModeBorderlessFullscreen => "Randloses Vollbild",
        TextKey::SettingsWindowModeFullscreen => "Vollbild",
        TextKey::SettingsResolution => "Anfangsauflösung",
        TextKey::SettingsResolutionWidth => "Breite",
        TextKey::SettingsResolutionHeight => "Höhe",
        TextKey::SettingsStartScene => "Startszene",
        TextKey::SettingsBrowseIcon => "Durchsuchen…",
        TextKey::FirstSceneDefault => "(erste Szene)",
        TextKey::NoneOption => "(keine)",
        TextKey::OpenFolder => "Ordner öffnen",
        TextKey::WindowsIconFilter => "Windows-Symbol",
        TextKey::IconReady => "✓ icon.ico bereit",
        TextKey::IconNotFound => "Symbol nicht gefunden",
        TextKey::ConsoleBadgeInfo => "INFO",
        TextKey::ConsoleBadgeWarn => "WARNUNG",
        TextKey::ConsoleBadgeError => "FEHLER",
        TextKey::TerminalCommandEmpty => "Leerer Befehl",
        TextKey::TerminalUnknownCommand => "Unbekannter Befehl: {command}",
        TextKey::TerminalUsageSubcommand => "Verwendung: zenith <Unterbefehl>",
        TextKey::TerminalUsageCreate => "Verwendung: zenith create <Typ>",
        TextKey::TerminalNameRequiresValue => "--name erfordert einen Wert",
        TextKey::TerminalPositionRequiresXyz => "--position erfordert x y z",
        TextKey::TerminalRotationRequiresXyz => "--rotation erfordert x y z",
        TextKey::TerminalScaleRequiresXyz => "--scale erfordert x y z",
        TextKey::TerminalInvalidCoordinate => "{axis} ungültig",
        TextKey::TerminalUnknownFlag => "Unbekanntes Flag: {flag}",
        TextKey::TerminalUsageMove => "Verwendung: zenith move <Entität> <x> <y> <z>",
        TextKey::TerminalUsageRotate => "Verwendung: zenith rotate <Entität> <x> <y> <z>",
        TextKey::TerminalUsageScale => "Verwendung: zenith scale <Entität> <x> <y> <z>",
        TextKey::TerminalUsageDelete => "Verwendung: zenith delete <Entität>",
        TextKey::TerminalUnknownSubcommand => "Unbekannter Unterbefehl: {subcommand}",
        TextKey::TerminalChangedDirectory => "(cd -> {path})",
        TextKey::TerminalDirectoryNotFound => "cd: Verzeichnis nicht gefunden: {path}",
        TextKey::TerminalSpawnFailed => "Prozess konnte nicht gestartet werden: {error}",
        TextKey::DefaultGameName => "Spiel",
        TextKey::ExportZpakError => "zpak-Fehler: {error}",
        TextKey::ExportRuntimeMissing => {
            "Runtime-Programm nicht gefunden: {path} (im Release-Modus bauen)"
        }
        TextKey::ExportCreateFailed => "{path} konnte nicht erstellt werden: {error}",
        TextKey::ExportCopyRuntimeFailed => "Runtime konnte nicht kopiert werden: {error}",
        TextKey::ExportReadManifestFailed => "Manifest konnte nicht gelesen werden: {error}",
        TextKey::ExportWriteManifestFailed => "Manifest konnte nicht geschrieben werden: {error}",
        TextKey::ExportCreateZpakFailed => "game.zpak konnte nicht erstellt werden: {error}",
        TextKey::ExportSerializeConfigFailed => {
            "zen.config konnte nicht serialisiert werden: {error}"
        }
        TextKey::ExportReadFileFailed => "{path} konnte nicht gelesen werden: {error}",
        TextKey::ExportWriteConfigFailed => "zen.config konnte nicht geschrieben werden: {error}",
        TextKey::ExportCopyFileFailed => "{path} konnte nicht kopiert werden: {error}",
        TextKey::ExportFolderMissing => "Ordner existiert nicht: {path}",
        TextKey::ExportUnreadableEntry => "Eintrag unlesbar: {error}",
        TextKey::ExportCopyFailed => "Kopieren nicht möglich: {error}",
        TextKey::ExportPathError => "{path}: {error}",
        TextKey::ExportInvalidPath => "Ungültiger Pfad: {error}",
        TextKey::ExportCargoSpawnFailed => "cargo konnte nicht ausgeführt werden: {error}",
        TextKey::ExportCargoBuildFailed => "cargo build --release fehlgeschlagen: {error}",
        TextKey::ExportCargoFailed => "cargo-Fehler: {error}",
    }
}
fn polish(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "GameDitor",
        TextKey::Hierarchy => "Hierarchia",
        TextKey::Explorer => "Eksplorator",
        TextKey::Components => "Komponenty",
        TextKey::Viewport => "Widok",
        TextKey::ExplorerPlaceholder => "Brak plików",
        TextKey::NoSelection => "Nic nie wybrano",
        TextKey::DemoPlane => "Płaszczyzna",
        TextKey::DemoCube => "Sześcian 1",
        TextKey::DemoCubeSecond => "Sześcian 2",
        TextKey::PrimitiveCube => "Sześcian",
        TextKey::DemoSphere => "Sfera",
        TextKey::DemoCapsule => "Kapsuła",
        TextKey::DemoEmpty => "Pusta encja",
        TextKey::DemoFolder => "Katalog",
        TextKey::FolderNoComponents => "Folder organizacyjny: nie przyjmuje komponentów",
        TextKey::DemoCamera => "Kamera",
        TextKey::DemoLight => "Światło kierunkowe",
        TextKey::DemoLightSecondary => "Światło tylne",
        TextKey::DemoParent => "Rodzic",
        TextKey::DemoChild => "Dziecko",
        TextKey::DeleteEntity => "Usuń",
        TextKey::DuplicateEntity => "Duplikuj",
        TextKey::FolderColor => "Kolor folderu",
        TextKey::FolderColorDefault => "Domyślny",
        TextKey::FolderColorRed => "Czerwony",
        TextKey::FolderColorOrange => "Pomarańczowy",
        TextKey::FolderColorYellow => "Żółty",
        TextKey::FolderColorGreen => "Zielony",
        TextKey::FolderColorCyan => "Cyjan",
        TextKey::FolderColorBlue => "Niebieski",
        TextKey::FolderColorPurple => "Fioletowy",
        TextKey::FolderColorPink => "Różowy",
        TextKey::FolderColorGray => "Szary",
        TextKey::ChannelR => "R",
        TextKey::ChannelG => "G",
        TextKey::ChannelB => "B",
        TextKey::HexField => "HEX",
        TextKey::ShadowCasting => "Rzuca cień",
        TextKey::Position => "Pozycja",
        TextKey::AxisX => "X",
        TextKey::AxisY => "Y",
        TextKey::AxisZ => "Z",
        TextKey::Rotation => "Obrót",
        TextKey::Scale => "Skala",
        TextKey::ComponentTransform => "Transformacja",
        TextKey::ComponentMesh => "Siatka",
        TextKey::ComponentMaterial => "Materiał",
        TextKey::Unassigned => "Brak",
        TextKey::ComponentLight => "Światło",
        TextKey::ComponentTexture => "Tekstura",
        TextKey::TextureWrapMode => "Tryb mapowania",
        TextKey::TextureTiling => "Powtarzanie",
        TextKey::TextureOffset => "Przesunięcie",
        TextKey::TextureUvRotation => "Obrót UV",
        TextKey::TextureWrapRepeat => "Powtórz",
        TextKey::TextureWrapClamp => "Ogranicz",
        TextKey::ComponentCamera => "Kamera",
        TextKey::ComponentCollider => "Kolider",
        TextKey::ComponentPhysics => "Fizyka",
        TextKey::ComponentUi => "UI",
        TextKey::ComponentTransform2D => "Transformacja 2D",
        TextKey::UiPresence => "Obecność",
        TextKey::ShowUi => "Pokaż UI",
        TextKey::ShowEditorUi => "UI edytora",
        TextKey::ShowGameUi => "UI gry",
        TextKey::ShowInViewport => "Pokaż w widoku",
        TextKey::UiPresenceIncidental => "Incydentalna",
        TextKey::UiPresenceDiegetic => "Diegetyczna",
        TextKey::UiLayer => "Warstwa",
        TextKey::UiSize => "Rozmiar",
        TextKey::UiPlane => "Płaszczyzna",
        TextKey::UiPlaneXy => "XY",
        TextKey::UiPlaneXz => "XZ",
        TextKey::UiPlaneZy => "ZY",
        TextKey::UiWidth => "Szerokość",
        TextKey::UiHeight => "Wysokość",
        TextKey::DemoUi => "Encja UI",
        TextKey::IncompatibleSpatial => {
            "Nie można mieszać komponentów 2D (UI) i 3D w tej samej encji"
        }
        TextKey::ColliderShape => "Kształt",
        TextKey::ShapeBox => "Pudełko",
        TextKey::ShapeSphere => "Sfera",
        TextKey::ShapeCapsule => "Kapsuła",
        TextKey::ShapeMesh => "Siatka",
        TextKey::ShapePlane => "Płaszczyzna",
        TextKey::ColliderTransform => "Transformacja lokalna",
        TextKey::ColliderOffset => "Przesunięcie",
        TextKey::Friction => "Tarcie",
        TextKey::Restitution => "Odbicie",
        TextKey::ContactOffset => "Margines kontaktu",
        TextKey::IsTrigger => "Jest wyzwalaczem",
        TextKey::BodyType => "Typ ciała",
        TextKey::BodyDynamic => "Dynamiczne",
        TextKey::BodyStatic => "Statyczne",
        TextKey::BodyKinematic => "Kinematyczne",
        TextKey::Mass => "Masa",
        TextKey::UseGravity => "Użyj grawitacji",
        TextKey::Pushable => "Można popychać",
        TextKey::FreezeRotation => "Zablokuj obrót",
        TextKey::ViewportSettings => "Ustawienia widoku",
        TextKey::SectionSceneViewport => "Scena / Widok",
        TextKey::ShowColliders => "Pokaż kolizje",
        TextKey::Projection => "Rzutowanie",
        TextKey::Perspective => "Perspektywa",
        TextKey::Orthographic => "Ortograficzna",
        TextKey::FieldOfView => "Pole widzenia",
        TextKey::OrthographicSize => "Rozmiar ortograficzny",
        TextKey::NearPlane => "Bliska płaszczyzna",
        TextKey::FarPlane => "Daleka płaszczyzna",
        TextKey::MainCamera => "Główna",
        TextKey::NoActiveCamera => "Brak aktywnej kamery w scenie",
        TextKey::Play => "Odtwórz",
        TextKey::StopPlay => "Zatrzymaj",
        TextKey::Playing => "W trakcie",
        TextKey::NoActiveCameraForPlay => {
            "Potrzebujesz aktywnej kamery z Transform, aby uruchomić tryb Play"
        }
        TextKey::Pause => "Pauza",
        TextKey::Resume => "Wznów",
        TextKey::Step => "Krok do przodu",
        TextKey::NoEmbeddedTexture => "Model nie ma osadzonej tekstury",
        TextKey::UseModelTexture => "Użyj tekstury modelu",
        TextKey::LightColor => "Kolor",
        TextKey::LightIntensity => "Natężenie",
        TextKey::ColorRed => "R",
        TextKey::ColorGreen => "G",
        TextKey::ColorBlue => "B",
        TextKey::Reset => "Resetuj",
        TextKey::ToolMove => "Przesuń",
        TextKey::ToolRotate => "Obróć",
        TextKey::ToolScale => "Skaluj",
        TextKey::UnnamedEntity => "Bez nazwy",
        TextKey::HierarchySelectedHidden => "Zawiera zaznaczenie",
        TextKey::ToolScaleUnavailable => "Skalowanie nie dotyczy tego typu encji",
        TextKey::FileMenu => "Plik",
        TextKey::SaveScene => "Zapisz",
        TextKey::OpenScene => "Otwórz",
        TextKey::OpenProject => "Otwórz projekt…",
        TextKey::NewProject => "Nowy projekt…",
        TextKey::ExportGame => "Eksportuj…",
        TextKey::ExportTitle => "Eksportuj grę",
        TextKey::GameName => "Nazwa gry",
        TextKey::OutputFolder => "Folder wyjściowy",
        TextKey::Browse => "Przeglądaj…",
        TextKey::WindowMode => "Tryb okna",
        TextKey::WindowMode1280 => "Okno (1280×720)",
        TextKey::WindowMode1920 => "Okno (1920×1080)",
        TextKey::WindowModeMaximized => "Zmaksymalizowane",
        TextKey::WindowModeFullscreen => "Pełny ekran",
        TextKey::Export => "Eksportuj",
        TextKey::ExportCompiling => "Kompilowanie runtime w trybie release…",
        TextKey::ExportPackaging => "Pakowanie gry…",
        TextKey::ExportDone => "Gra wyeksportowana",
        TextKey::ExportFailed => "Eksport nie powiódł się",
        TextKey::Discard => "Odrzuć",
        TextKey::UnsavedChanges => "Masz niezapisane zmiany",
        TextKey::NewScene => "Nowa scena",
        TextKey::Rename => "Zmień nazwę",
        TextKey::Delete => "Usuń",
        TextKey::Cancel => "Anuluj",
        TextKey::Search => "Szukaj…",
        TextKey::ViewGrid => "Siatka",
        TextKey::ViewList => "Lista",
        TextKey::IconSize => "Rozmiar ikon",
        TextKey::DropToImport => "Upuść tutaj, aby zaimportować",
        TextKey::ElementOne => "obiekt",
        TextKey::ElementMany => "obiekty",
        TextKey::SceneFileType => "Scena GameNgine",
        TextKey::ExportSummary => "Podsumowanie konfiguracji (zen.config)",
        TextKey::ExportOpenSettings => "Otwórz ustawienia gry",
        TextKey::ExportScenes => "Sceny do uwzględnienia w buildzie",
        TextKey::ExportPlatform => "Platforma docelowa",
        TextKey::ExportPlatformWindows => "Windows x64",
        TextKey::ExportPlatformLinux => "Linux",
        TextKey::ExportPlatformAndroid => "Android",
        TextKey::ExportComingSoon => "Wkrótce",
        TextKey::ExportModePacked => "Pakiet binarny (game.zpak)",
        TextKey::ExportModeOpenFolder => "Otwarty folder (debugowanie/mody)",
        TextKey::ExportZpakFile => "Plik pakietu",
        TextKey::ExportEmbedIcon => "Osadź .ico w pliku wykonywalnym",
        TextKey::WorldRoot => "Świat",
        TextKey::TransformSpaceLocal => "Lokalny",
        TextKey::TransformSpaceGlobal => "Globalny",
        TextKey::Parental => "Rodzicielski",
        TextKey::ClearParentInverse => "Wyczyść macierz odwrotną",
        TextKey::ColorPicker => "Próbnik kolorów",
        TextKey::Hex => "HEX",
        TextKey::Copy => "Kopiuj",
        TextKey::ComponentScript => "Skrypt",
        TextKey::NoScript => "Brak skryptu",
        TextKey::ScriptPath => "Plik",
        TextKey::CreateScript => "Utwórz skrypt",
        TextKey::ScriptName => "Nazwa skryptu",
        TextKey::Create => "Utwórz",
        TextKey::Reload => "Przeładuj",
        TextKey::ScriptVariables => "Zmienne publiczne",
        TextKey::MoveUp => "Przenieś w górę",
        TextKey::MoveDown => "Przenieś w dół",
        TextKey::ScriptNoProject => "Otwórz projekt, aby tworzyć skrypty",
        TextKey::Edit => "Edytuj",
        TextKey::Line => "Linia",
        TextKey::Column => "Kol",
        TextKey::Save => "Zapisz",
        TextKey::Saved => "Zapisano",
        TextKey::Close => "Zamknij",
        TextKey::Preferences => "Preferencje",
        TextKey::Language => "Język",
        TextKey::LanguageEnglish => "Angielski",
        TextKey::LanguageSpanish => "Hiszpański",
        TextKey::LightType => "Typ",
        TextKey::PointLight => "Światło punktowe",
        TextKey::SpotLight => "Światło reflektorowe",
        TextKey::AreaLight => "Światło kwadratowe",
        TextKey::LightRange => "Zasięg",
        TextKey::LightInnerAngle => "Kąt wewnętrzny",
        TextKey::LightOuterAngle => "Kąt zewnętrzny",
        TextKey::LightAreaSize => "Rozmiar",
        TextKey::ShowLogicalEntities => "Pokaż encje logiczne",
        TextKey::ShowLighting => "Pokaż oświetlenie",
        TextKey::ChangeName => "Zmień nazwę",
        TextKey::Console => "Konsola",
        TextKey::ConsoleLogs => "Błędy / Logi",
        TextKey::ConsoleTerminal => "Terminal",
        TextKey::ConsoleFilterAll => "Wszystkie",
        TextKey::ConsoleFilterWarnings => "Ostrzeżenia",
        TextKey::ConsoleFilterErrors => "Błędy",
        TextKey::ConsoleFilterInfo => "Informacje",
        TextKey::ConsoleSearchPlaceholder => "Filtruj logi...",
        TextKey::ConsoleClear => "Wyczyść",
        TextKey::ConsoleCopyAll => "Kopiuj wszystko",
        TextKey::ConsoleNoLogs => "Brak logów do wyświetlenia",
        TextKey::ConsoleOpenInEditor => "Otwórz w edytorze",
        TextKey::ConsoleErrorSingular => "błąd",
        TextKey::ConsoleErrorPlural => "błędy",
        TextKey::ConsoleWarningSingular => "ostrzeżenie",
        TextKey::ConsoleWarningPlural => "ostrzeżenia",
        TextKey::ConsoleLuaRuntime => "Runtime Lua 5.4",
        TextKey::TerminalTitle => "Terminal",
        TextKey::TerminalWelcome => {
            "Witaj w terminalu systemu. Wpisz `zenith help`, aby zobaczyć dostępne polecenia."
        }
        TextKey::TerminalPlaceholder => "Wpisz polecenie...",
        TextKey::TerminalPromptPrefix => ">",
        TextKey::TerminalHelpHint => "zenith help",
        TextKey::TerminalClearOutput => "Wyczyść wyjście",
        TextKey::TerminalCopyOutput => "Kopiuj wyjście",
        TextKey::TerminalOptions => "Opcje / bieżąca ścieżka",
        TextKey::SettingsTitle => "Ustawienia gry",
        TextKey::SettingsGameName => "Nazwa gry / .exe",
        TextKey::SettingsWindowTitle => "Tytuł okna",
        TextKey::SettingsIconPath => "Ścieżka ikony (.ico)",
        TextKey::SettingsWindowMode => "Tryb okna",
        TextKey::SettingsWindowModeWindowed => "Okno",
        TextKey::SettingsWindowModeMaximized => "Zmaksymalizowane",
        TextKey::SettingsWindowModeBorderlessFullscreen => "Pełny ekran bez ramek",
        TextKey::SettingsWindowModeFullscreen => "Pełny ekran",
        TextKey::SettingsResolution => "Rozdzielczość początkowa",
        TextKey::SettingsResolutionWidth => "Szerokość",
        TextKey::SettingsResolutionHeight => "Wysokość",
        TextKey::SettingsStartScene => "Scena startowa",
        TextKey::SettingsBrowseIcon => "Przeglądaj…",
        TextKey::FirstSceneDefault => "(pierwsza scena)",
        TextKey::NoneOption => "(brak)",
        TextKey::OpenFolder => "Otwórz folder",
        TextKey::WindowsIconFilter => "Ikona Windows",
        TextKey::IconReady => "✓ icon.ico gotowy",
        TextKey::IconNotFound => "nie znaleziono ikony",
        TextKey::ConsoleBadgeInfo => "INFO",
        TextKey::ConsoleBadgeWarn => "OSTRZEŻENIE",
        TextKey::ConsoleBadgeError => "BŁĄD",
        TextKey::TerminalCommandEmpty => "puste polecenie",
        TextKey::TerminalUnknownCommand => "nieznane polecenie: {command}",
        TextKey::TerminalUsageSubcommand => "użycie: zenith <podpolecenie>",
        TextKey::TerminalUsageCreate => "użycie: zenith create <typ>",
        TextKey::TerminalNameRequiresValue => "--name wymaga wartości",
        TextKey::TerminalPositionRequiresXyz => "--position wymaga x y z",
        TextKey::TerminalRotationRequiresXyz => "--rotation wymaga x y z",
        TextKey::TerminalScaleRequiresXyz => "--scale wymaga x y z",
        TextKey::TerminalInvalidCoordinate => "nieprawidłowy {axis}",
        TextKey::TerminalUnknownFlag => "nieznana flaga: {flag}",
        TextKey::TerminalUsageMove => "użycie: zenith move <encja> <x> <y> <z>",
        TextKey::TerminalUsageRotate => "użycie: zenith rotate <encja> <x> <y> <z>",
        TextKey::TerminalUsageScale => "użycie: zenith scale <encja> <x> <y> <z>",
        TextKey::TerminalUsageDelete => "użycie: zenith delete <encja>",
        TextKey::TerminalUnknownSubcommand => "nieznane podpolecenie: {subcommand}",
        TextKey::TerminalChangedDirectory => "(cd -> {path})",
        TextKey::TerminalDirectoryNotFound => "cd: katalog nie istnieje: {path}",
        TextKey::TerminalSpawnFailed => "nie udało się uruchomić procesu: {error}",
        TextKey::DefaultGameName => "Gra",
        TextKey::ExportZpakError => "błąd zpak: {error}",
        TextKey::ExportRuntimeMissing => {
            "nie znaleziono pliku wykonywalnego runtime: {path} (zbuduj w trybie release)"
        }
        TextKey::ExportCreateFailed => "nie udało się utworzyć {path}: {error}",
        TextKey::ExportCopyRuntimeFailed => "nie udało się skopiować runtime: {error}",
        TextKey::ExportReadManifestFailed => "nie udało się odczytać manifestu: {error}",
        TextKey::ExportWriteManifestFailed => "nie udało się zapisać manifestu: {error}",
        TextKey::ExportCreateZpakFailed => "nie udało się utworzyć game.zpak: {error}",
        TextKey::ExportSerializeConfigFailed => "nie udało się zserializować zen.config: {error}",
        TextKey::ExportReadFileFailed => "nie udało się odczytać {path}: {error}",
        TextKey::ExportWriteConfigFailed => "nie udało się zapisać zen.config: {error}",
        TextKey::ExportCopyFileFailed => "nie udało się skopiować {path}: {error}",
        TextKey::ExportFolderMissing => "folder nie istnieje: {path}",
        TextKey::ExportUnreadableEntry => "nieczytelny wpis: {error}",
        TextKey::ExportCopyFailed => "nie udało się skopiować: {error}",
        TextKey::ExportPathError => "{path}: {error}",
        TextKey::ExportInvalidPath => "nieprawidłowa ścieżka: {error}",
        TextKey::ExportCargoSpawnFailed => "nie udało się uruchomić cargo: {error}",
        TextKey::ExportCargoBuildFailed => "cargo build --release nie powiodło się: {error}",
        TextKey::ExportCargoFailed => "błąd cargo: {error}",
    }
}
fn russian(key: TextKey) -> &'static str {
    match key {
        TextKey::Hierarchy => "Иерархия",
        TextKey::Components => "Компоненты",
        TextKey::Viewport => "Вид",
        TextKey::Console => "Консоль",
        TextKey::Export => "Экспорт",
        TextKey::Preferences => "Настройки",
        _ => spanish(key),
    }
}
fn japanese(key: TextKey) -> &'static str {
    match key {
        TextKey::Hierarchy => "階層",
        TextKey::Components => "コンポーネント",
        TextKey::Viewport => "ビューポート",
        TextKey::Console => "コンソール",
        TextKey::Export => "エクスポート",
        TextKey::Preferences => "設定",
        _ => spanish(key),
    }
}
fn chinese_simplified(key: TextKey) -> &'static str {
    match key {
        TextKey::Hierarchy => "层级",
        TextKey::Components => "组件",
        TextKey::Viewport => "视口",
        TextKey::Console => "控制台",
        TextKey::Export => "导出",
        TextKey::Preferences => "首选项",
        _ => spanish(key),
    }
}
fn chinese_traditional(key: TextKey) -> &'static str {
    match key {
        TextKey::Hierarchy => "階層",
        TextKey::Components => "元件",
        TextKey::Viewport => "視埠",
        TextKey::Console => "主控台",
        TextKey::Export => "匯出",
        TextKey::Preferences => "偏好設定",
        _ => spanish(key),
    }
}
fn korean(key: TextKey) -> &'static str {
    match key {
        TextKey::Hierarchy => "계층",
        TextKey::Components => "구성 요소",
        TextKey::Viewport => "뷰포트",
        TextKey::Console => "콘솔",
        TextKey::Export => "내보내기",
        TextKey::Preferences => "환경설정",
        _ => spanish(key),
    }
}
fn english(key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => "GameDitor",
        TextKey::Hierarchy => "Hierarchy",
        TextKey::Explorer => "Explorer",
        TextKey::Components => "Components",
        TextKey::Viewport => "Viewport",
        TextKey::ExplorerPlaceholder => "No files yet",
        TextKey::NoSelection => "Nothing selected",
        TextKey::DemoPlane => "Plane",
        TextKey::DemoCube => "Cube 1",
        TextKey::DemoCubeSecond => "Cube 2",
        TextKey::PrimitiveCube => "Cube",
        TextKey::DemoSphere => "Sphere",
        TextKey::DemoCapsule => "Capsule",
        TextKey::DemoEmpty => "Empty entity",
        TextKey::DemoFolder => "Folder",
        TextKey::FolderNoComponents => "Organization folder: it does not accept components",
        TextKey::DemoCamera => "Camera",
        TextKey::DemoLight => "Directional light",
        TextKey::DemoLightSecondary => "Back light",
        TextKey::DemoParent => "Parent",
        TextKey::DemoChild => "Child",
        TextKey::DeleteEntity => "Delete",
        TextKey::DuplicateEntity => "Duplicate",
        TextKey::FolderColor => "Folder color",
        TextKey::FolderColorDefault => "Default",
        TextKey::FolderColorRed => "Red",
        TextKey::FolderColorOrange => "Orange",
        TextKey::FolderColorYellow => "Yellow",
        TextKey::FolderColorGreen => "Green",
        TextKey::FolderColorCyan => "Cyan",
        TextKey::FolderColorBlue => "Blue",
        TextKey::FolderColorPurple => "Purple",
        TextKey::FolderColorPink => "Pink",
        TextKey::FolderColorGray => "Gray",
        TextKey::ChannelR => "R",
        TextKey::ChannelG => "G",
        TextKey::ChannelB => "B",
        TextKey::HexField => "HEX",
        TextKey::ShadowCasting => "Casts shadow",
        TextKey::Position => "Position",
        TextKey::AxisX => "X",
        TextKey::AxisY => "Y",
        TextKey::AxisZ => "Z",
        TextKey::Rotation => "Rotation",
        TextKey::Scale => "Scale",
        TextKey::ComponentTransform => "Transform",
        TextKey::ComponentMesh => "Mesh",
        TextKey::ComponentMaterial => "Material",
        TextKey::Unassigned => "None",
        TextKey::ComponentLight => "Light",
        TextKey::ComponentTexture => "Texture",
        TextKey::TextureWrapMode => "Wrap Mode",
        TextKey::TextureTiling => "Tiling",
        TextKey::TextureOffset => "Offset",
        TextKey::TextureUvRotation => "UV Rotation",
        TextKey::TextureWrapRepeat => "Repeat",
        TextKey::TextureWrapClamp => "Clamp",
        TextKey::ComponentCamera => "Camera",
        TextKey::ComponentCollider => "Collider",
        TextKey::ComponentPhysics => "Physics",
        TextKey::ComponentUi => "UI",
        TextKey::ComponentTransform2D => "Transform 2D",
        TextKey::UiPresence => "Presence",
        TextKey::ShowUi => "Show UI",
        TextKey::ShowEditorUi => "Editor UI",
        TextKey::ShowGameUi => "Game UI",
        TextKey::ShowInViewport => "Show in Viewport",
        TextKey::UiPresenceIncidental => "Incidental",
        TextKey::UiPresenceDiegetic => "Diegetic",
        TextKey::UiLayer => "Layer",
        TextKey::UiSize => "Size",
        TextKey::UiPlane => "Plane",
        TextKey::UiPlaneXy => "XY",
        TextKey::UiPlaneXz => "XZ",
        TextKey::UiPlaneZy => "ZY",
        TextKey::UiWidth => "Width",
        TextKey::UiHeight => "Height",
        TextKey::DemoUi => "UI entity",
        TextKey::IncompatibleSpatial => {
            "2D (UI) and 3D components cannot be mixed in the same entity"
        }
        TextKey::ColliderShape => "Shape",
        TextKey::ShapeBox => "Box",
        TextKey::ShapeSphere => "Sphere",
        TextKey::ShapeCapsule => "Capsule",
        TextKey::ShapeMesh => "Mesh",
        TextKey::ShapePlane => "Plane",
        TextKey::ColliderTransform => "Local transform",
        TextKey::ColliderOffset => "Offset",
        TextKey::Friction => "Friction",
        TextKey::Restitution => "Restitution",
        TextKey::ContactOffset => "Contact Offset",
        TextKey::IsTrigger => "Is trigger",
        TextKey::BodyType => "Body type",
        TextKey::BodyDynamic => "Dynamic",
        TextKey::BodyStatic => "Static",
        TextKey::BodyKinematic => "Kinematic",
        TextKey::Mass => "Mass",
        TextKey::UseGravity => "Use gravity",
        TextKey::Pushable => "Pushable",
        TextKey::FreezeRotation => "Freeze rotation",
        TextKey::ViewportSettings => "Viewport settings",
        TextKey::SectionSceneViewport => "Scene / Viewport",
        TextKey::ShowColliders => "Show colliders",
        TextKey::Projection => "Projection",
        TextKey::Perspective => "Perspective",
        TextKey::Orthographic => "Orthographic",
        TextKey::FieldOfView => "Field of view",
        TextKey::OrthographicSize => "Orthographic size",
        TextKey::NearPlane => "Near plane",
        TextKey::FarPlane => "Far plane",
        TextKey::MainCamera => "Main",
        TextKey::NoActiveCamera => "There is no active camera in the scene",
        TextKey::Play => "Play",
        TextKey::StopPlay => "Stop",
        TextKey::Playing => "Running",
        TextKey::NoActiveCameraForPlay => {
            "You need an active camera with a Transform to start Play mode"
        }
        TextKey::Pause => "Pause",
        TextKey::Resume => "Resume",
        TextKey::Step => "Step forward",
        TextKey::NoEmbeddedTexture => "The model has no embedded texture",
        TextKey::UseModelTexture => "Use model texture",
        TextKey::LightColor => "Color",
        TextKey::LightIntensity => "Intensity",
        TextKey::ColorRed => "R",
        TextKey::ColorGreen => "G",
        TextKey::ColorBlue => "B",
        TextKey::Reset => "Reset",
        TextKey::ToolMove => "Move",
        TextKey::ToolRotate => "Rotate",
        TextKey::ToolScale => "Scale",
        TextKey::UnnamedEntity => "Unnamed",
        TextKey::HierarchySelectedHidden => "Contains the selection",
        TextKey::ToolScaleUnavailable => "Scale does not apply to this entity type",
        TextKey::FileMenu => "File",
        TextKey::SaveScene => "Save",
        TextKey::OpenScene => "Open",
        TextKey::OpenProject => "Open project…",
        TextKey::NewProject => "New project…",
        TextKey::ExportGame => "Export…",
        TextKey::ExportTitle => "Export game",
        TextKey::GameName => "Game name",
        TextKey::OutputFolder => "Output folder",
        TextKey::Browse => "Browse…",
        TextKey::WindowMode => "Window mode",
        TextKey::WindowMode1280 => "Window (1280×720)",
        TextKey::WindowMode1920 => "Window (1920×1080)",
        TextKey::WindowModeMaximized => "Maximized",
        TextKey::WindowModeFullscreen => "Fullscreen",
        TextKey::Export => "Export",
        TextKey::ExportCompiling => "Compiling the runtime in release…",
        TextKey::ExportPackaging => "Packaging the game…",
        TextKey::ExportDone => "Game exported",
        TextKey::ExportFailed => "Export failed",
        TextKey::Discard => "Discard",
        TextKey::UnsavedChanges => "You have unsaved changes",
        TextKey::NewScene => "New scene",
        TextKey::Rename => "Rename",
        TextKey::Delete => "Delete",
        TextKey::Cancel => "Cancel",
        TextKey::Search => "Search…",
        TextKey::ViewGrid => "Grid",
        TextKey::ViewList => "List",
        TextKey::IconSize => "Icon size",
        TextKey::DropToImport => "Drop to import here",
        TextKey::ElementOne => "element",
        TextKey::ElementMany => "elements",
        TextKey::SceneFileType => "GameNgine scene",
        TextKey::ExportSummary => "Configuration summary (zen.config)",
        TextKey::ExportOpenSettings => "Open game settings",
        TextKey::ExportScenes => "Scenes to include in build",
        TextKey::ExportPlatform => "Target platform",
        TextKey::ExportPlatformWindows => "Windows x64",
        TextKey::ExportPlatformLinux => "Linux",
        TextKey::ExportPlatformAndroid => "Android",
        TextKey::ExportComingSoon => "Coming soon",
        TextKey::ExportModePacked => "Binary package (game.zpak)",
        TextKey::ExportModeOpenFolder => "Open folder (debug/mods)",
        TextKey::ExportZpakFile => "Package file",
        TextKey::ExportEmbedIcon => "Embed .ico in the executable",
        TextKey::WorldRoot => "World",
        TextKey::TransformSpaceLocal => "Local",
        TextKey::TransformSpaceGlobal => "Global",
        TextKey::Parental => "Parent",
        TextKey::ClearParentInverse => "Clear inverse matrix",
        TextKey::ColorPicker => "Color picker",
        TextKey::Hex => "HEX",
        TextKey::Copy => "Copy",
        TextKey::ComponentScript => "Script",
        TextKey::NoScript => "No script",
        TextKey::ScriptPath => "File",
        TextKey::CreateScript => "Create script",
        TextKey::ScriptName => "Script name",
        TextKey::Create => "Create",
        TextKey::Reload => "Reload",
        TextKey::ScriptVariables => "Public variables",
        TextKey::MoveUp => "Move up",
        TextKey::MoveDown => "Move down",
        TextKey::ScriptNoProject => "Open a project to create scripts",
        TextKey::Edit => "Edit",
        TextKey::Line => "Line",
        TextKey::Column => "Col",
        TextKey::Save => "Save",
        TextKey::Saved => "Saved",
        TextKey::Close => "Close",
        TextKey::Preferences => "Preferences",
        TextKey::Language => "Language",
        TextKey::LanguageEnglish => "English",
        TextKey::LanguageSpanish => "Español",
        TextKey::LightType => "Type",
        TextKey::PointLight => "Point light",
        TextKey::SpotLight => "Spot light",
        TextKey::AreaLight => "Square light",
        TextKey::LightRange => "Range",
        TextKey::LightInnerAngle => "Inner angle",
        TextKey::LightOuterAngle => "Outer angle",
        TextKey::LightAreaSize => "Size",
        TextKey::ShowLogicalEntities => "Show logical entities",
        TextKey::ShowLighting => "Show lighting",
        TextKey::ChangeName => "Change name",
        TextKey::Console => "Console",
        TextKey::ConsoleLogs => "Errors / Logs",
        TextKey::ConsoleTerminal => "Terminal",
        TextKey::ConsoleFilterAll => "All",
        TextKey::ConsoleFilterWarnings => "Warnings",
        TextKey::ConsoleFilterErrors => "Errors",
        TextKey::ConsoleFilterInfo => "Info",
        TextKey::ConsoleSearchPlaceholder => "Filter logs...",
        TextKey::ConsoleClear => "Clear",
        TextKey::ConsoleCopyAll => "Copy all",
        TextKey::ConsoleNoLogs => "No logs to show",
        TextKey::ConsoleOpenInEditor => "Open in editor",
        TextKey::ConsoleErrorSingular => "error",
        TextKey::ConsoleErrorPlural => "errors",
        TextKey::ConsoleWarningSingular => "warning",
        TextKey::ConsoleWarningPlural => "warnings",
        TextKey::ConsoleLuaRuntime => "Lua 5.4 runtime",
        TextKey::TerminalTitle => "Terminal",
        TextKey::TerminalWelcome => {
            "Welcome to the OS terminal. Type `zenith help` to see available commands."
        }
        TextKey::TerminalPlaceholder => "Type a command...",
        TextKey::TerminalPromptPrefix => ">",
        TextKey::TerminalHelpHint => "zenith help",
        TextKey::TerminalClearOutput => "Clear output",
        TextKey::TerminalCopyOutput => "Copy output",
        TextKey::TerminalOptions => "Options / current path",
        TextKey::SettingsTitle => "Game settings",
        TextKey::SettingsGameName => "Game name / .exe",
        TextKey::SettingsWindowTitle => "Window title",
        TextKey::SettingsIconPath => "Icon path (.ico)",
        TextKey::SettingsWindowMode => "Window mode",
        TextKey::SettingsWindowModeWindowed => "Windowed",
        TextKey::SettingsWindowModeMaximized => "Maximized",
        TextKey::SettingsWindowModeBorderlessFullscreen => "Borderless fullscreen",
        TextKey::SettingsWindowModeFullscreen => "Fullscreen",
        TextKey::SettingsResolution => "Initial resolution",
        TextKey::SettingsResolutionWidth => "Width",
        TextKey::SettingsResolutionHeight => "Height",
        TextKey::SettingsStartScene => "Start scene",
        TextKey::SettingsBrowseIcon => "Browse…",
        TextKey::FirstSceneDefault => "(first scene)",
        TextKey::NoneOption => "(none)",
        TextKey::OpenFolder => "Open folder",
        TextKey::WindowsIconFilter => "Windows icon",
        TextKey::IconReady => "✓ icon.ico ready",
        TextKey::IconNotFound => "icon not found",
        TextKey::ConsoleBadgeInfo => "INFO",
        TextKey::ConsoleBadgeWarn => "WARN",
        TextKey::ConsoleBadgeError => "ERROR",
        TextKey::TerminalCommandEmpty => "empty command",
        TextKey::TerminalUnknownCommand => "unknown command: {command}",
        TextKey::TerminalUsageSubcommand => "usage: zenith <subcommand>",
        TextKey::TerminalUsageCreate => "usage: zenith create <type>",
        TextKey::TerminalNameRequiresValue => "--name requires a value",
        TextKey::TerminalPositionRequiresXyz => "--position requires x y z",
        TextKey::TerminalRotationRequiresXyz => "--rotation requires x y z",
        TextKey::TerminalScaleRequiresXyz => "--scale requires x y z",
        TextKey::TerminalInvalidCoordinate => "invalid {axis}",
        TextKey::TerminalUnknownFlag => "unknown flag: {flag}",
        TextKey::TerminalUsageMove => "usage: zenith move <entity> <x> <y> <z>",
        TextKey::TerminalUsageRotate => "usage: zenith rotate <entity> <x> <y> <z>",
        TextKey::TerminalUsageScale => "usage: zenith scale <entity> <x> <y> <z>",
        TextKey::TerminalUsageDelete => "usage: zenith delete <entity>",
        TextKey::TerminalUnknownSubcommand => "unknown subcommand: {subcommand}",
        TextKey::TerminalChangedDirectory => "(cd -> {path})",
        TextKey::TerminalDirectoryNotFound => "cd: no such directory: {path}",
        TextKey::TerminalSpawnFailed => "failed to spawn: {error}",
        TextKey::DefaultGameName => "Game",
        TextKey::ExportZpakError => "zpak error: {error}",
        TextKey::ExportRuntimeMissing => "runtime executable not found: {path} (build in release)",
        TextKey::ExportCreateFailed => "could not create {path}: {error}",
        TextKey::ExportCopyRuntimeFailed => "could not copy runtime: {error}",
        TextKey::ExportReadManifestFailed => "could not read manifest: {error}",
        TextKey::ExportWriteManifestFailed => "could not write manifest: {error}",
        TextKey::ExportCreateZpakFailed => "could not create game.zpak: {error}",
        TextKey::ExportSerializeConfigFailed => "could not serialize zen.config: {error}",
        TextKey::ExportReadFileFailed => "could not read {path}: {error}",
        TextKey::ExportWriteConfigFailed => "could not write zen.config: {error}",
        TextKey::ExportCopyFileFailed => "could not copy {path}: {error}",
        TextKey::ExportFolderMissing => "folder does not exist: {path}",
        TextKey::ExportUnreadableEntry => "unreadable entry: {error}",
        TextKey::ExportCopyFailed => "could not copy: {error}",
        TextKey::ExportPathError => "{path}: {error}",
        TextKey::ExportInvalidPath => "invalid path: {error}",
        TextKey::ExportCargoSpawnFailed => "could not run cargo: {error}",
        TextKey::ExportCargoBuildFailed => "cargo build --release failed: {error}",
        TextKey::ExportCargoFailed => "cargo error: {error}",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_contiene_todas_las_variantes_del_enum() {
        macro_rules! check_all_variants {
            ($($variant:ident),* $(,)?) => {{
                let variants = [$(TextKey::$variant),*];
                let exhaustive = |key: TextKey| match key {
                    $(TextKey::$variant => (),)*
                };
                let _ = exhaustive;
                assert_eq!(
                    TextKey::ALL.len(),
                    variants.len(),
                    "TextKey::ALL debe tener una entrada por variante del enum"
                );
                let unique: std::collections::HashSet<TextKey> =
                    TextKey::ALL.into_iter().collect();
                assert_eq!(
                    unique.len(),
                    TextKey::ALL.len(),
                    "TextKey::ALL no debe contener duplicados"
                );
                for variant in variants {
                    assert!(
                        TextKey::ALL.contains(&variant),
                        "falta {variant:?} en TextKey::ALL"
                    );
                }
            }};
        }
        check_all_variants!(
            AppTitle,
            Hierarchy,
            Explorer,
            Components,
            Viewport,
            ExplorerPlaceholder,
            NoSelection,
            DemoPlane,
            DemoCube,
            DemoCubeSecond,
            PrimitiveCube,
            DemoSphere,
            DemoCapsule,
            DemoEmpty,
            DemoFolder,
            FolderNoComponents,
            DemoCamera,
            DemoLight,
            DemoLightSecondary,
            DemoParent,
            DemoChild,
            DeleteEntity,
            DuplicateEntity,
            FolderColor,
            FolderColorDefault,
            FolderColorRed,
            FolderColorOrange,
            FolderColorYellow,
            FolderColorGreen,
            FolderColorCyan,
            FolderColorBlue,
            FolderColorPurple,
            FolderColorPink,
            FolderColorGray,
            ChannelR,
            ChannelG,
            ChannelB,
            HexField,
            ShadowCasting,
            Position,
            AxisX,
            AxisY,
            AxisZ,
            Rotation,
            Scale,
            ComponentTransform,
            ComponentMesh,
            ComponentMaterial,
            Unassigned,
            ComponentLight,
            ComponentTexture,
            TextureWrapMode,
            TextureTiling,
            TextureOffset,
            TextureUvRotation,
            TextureWrapRepeat,
            TextureWrapClamp,
            ComponentCamera,
            ComponentCollider,
            ComponentPhysics,
            ComponentUi,
            ComponentTransform2D,
            UiPresence,
            ShowUi,
            ShowEditorUi,
            ShowGameUi,
            ShowInViewport,
            UiPresenceIncidental,
            UiPresenceDiegetic,
            UiLayer,
            UiSize,
            UiPlane,
            UiPlaneXy,
            UiPlaneXz,
            UiPlaneZy,
            UiWidth,
            UiHeight,
            DemoUi,
            IncompatibleSpatial,
            ColliderShape,
            ShapeBox,
            ShapeSphere,
            ShapeCapsule,
            ShapeMesh,
            ShapePlane,
            ColliderTransform,
            ColliderOffset,
            Friction,
            Restitution,
            ContactOffset,
            IsTrigger,
            BodyType,
            BodyDynamic,
            BodyStatic,
            BodyKinematic,
            Mass,
            UseGravity,
            Pushable,
            FreezeRotation,
            ViewportSettings,
            SectionSceneViewport,
            ShowColliders,
            Projection,
            Perspective,
            Orthographic,
            FieldOfView,
            OrthographicSize,
            NearPlane,
            FarPlane,
            MainCamera,
            NoActiveCamera,
            Play,
            StopPlay,
            Playing,
            NoActiveCameraForPlay,
            Pause,
            Resume,
            Step,
            NoEmbeddedTexture,
            UseModelTexture,
            LightColor,
            LightIntensity,
            ColorRed,
            ColorGreen,
            ColorBlue,
            Reset,
            ToolMove,
            ToolRotate,
            ToolScale,
            UnnamedEntity,
            HierarchySelectedHidden,
            ToolScaleUnavailable,
            FileMenu,
            SaveScene,
            OpenScene,
            OpenProject,
            NewProject,
            ExportGame,
            ExportTitle,
            GameName,
            OutputFolder,
            Browse,
            WindowMode,
            WindowMode1280,
            WindowMode1920,
            WindowModeMaximized,
            WindowModeFullscreen,
            Export,
            ExportCompiling,
            ExportPackaging,
            ExportDone,
            ExportFailed,
            Discard,
            UnsavedChanges,
            NewScene,
            Rename,
            Delete,
            Cancel,
            Search,
            ViewGrid,
            ViewList,
            IconSize,
            DropToImport,
            ElementOne,
            ElementMany,
            SceneFileType,
            ExportSummary,
            ExportOpenSettings,
            ExportScenes,
            ExportPlatform,
            ExportPlatformWindows,
            ExportPlatformLinux,
            ExportPlatformAndroid,
            ExportComingSoon,
            ExportModePacked,
            ExportModeOpenFolder,
            ExportZpakFile,
            ExportEmbedIcon,
            WorldRoot,
            TransformSpaceLocal,
            TransformSpaceGlobal,
            Parental,
            ClearParentInverse,
            ColorPicker,
            Hex,
            Copy,
            ComponentScript,
            NoScript,
            ScriptPath,
            CreateScript,
            ScriptName,
            Create,
            Reload,
            ScriptVariables,
            MoveUp,
            MoveDown,
            ScriptNoProject,
            Edit,
            Line,
            Column,
            Save,
            Saved,
            Close,
            Preferences,
            Language,
            LanguageEnglish,
            LanguageSpanish,
            LightType,
            PointLight,
            SpotLight,
            AreaLight,
            LightRange,
            LightInnerAngle,
            LightOuterAngle,
            LightAreaSize,
            ShowLogicalEntities,
            ShowLighting,
            ChangeName,
            Console,
            ConsoleLogs,
            ConsoleTerminal,
            ConsoleFilterAll,
            ConsoleFilterWarnings,
            ConsoleFilterErrors,
            ConsoleFilterInfo,
            ConsoleSearchPlaceholder,
            ConsoleClear,
            ConsoleCopyAll,
            ConsoleNoLogs,
            ConsoleOpenInEditor,
            ConsoleErrorSingular,
            ConsoleErrorPlural,
            ConsoleWarningSingular,
            ConsoleWarningPlural,
            ConsoleLuaRuntime,
            TerminalTitle,
            TerminalWelcome,
            TerminalPlaceholder,
            TerminalPromptPrefix,
            TerminalHelpHint,
            TerminalClearOutput,
            TerminalCopyOutput,
            TerminalOptions,
            SettingsTitle,
            SettingsGameName,
            SettingsWindowTitle,
            SettingsIconPath,
            SettingsWindowMode,
            SettingsWindowModeWindowed,
            SettingsWindowModeMaximized,
            SettingsWindowModeBorderlessFullscreen,
            SettingsWindowModeFullscreen,
            SettingsResolution,
            SettingsResolutionWidth,
            SettingsResolutionHeight,
            SettingsStartScene,
            SettingsBrowseIcon,
            FirstSceneDefault,
            NoneOption,
            OpenFolder,
            WindowsIconFilter,
            IconReady,
            IconNotFound,
            ConsoleBadgeInfo,
            ConsoleBadgeWarn,
            ConsoleBadgeError,
            TerminalCommandEmpty,
            TerminalUnknownCommand,
            TerminalUsageSubcommand,
            TerminalUsageCreate,
            TerminalNameRequiresValue,
            TerminalPositionRequiresXyz,
            TerminalRotationRequiresXyz,
            TerminalScaleRequiresXyz,
            TerminalInvalidCoordinate,
            TerminalUnknownFlag,
            TerminalUsageMove,
            TerminalUsageRotate,
            TerminalUsageScale,
            TerminalUsageDelete,
            TerminalUnknownSubcommand,
            TerminalChangedDirectory,
            TerminalDirectoryNotFound,
            TerminalSpawnFailed,
            DefaultGameName,
            ExportZpakError,
            ExportRuntimeMissing,
            ExportCreateFailed,
            ExportCopyRuntimeFailed,
            ExportReadManifestFailed,
            ExportWriteManifestFailed,
            ExportCreateZpakFailed,
            ExportSerializeConfigFailed,
            ExportReadFileFailed,
            ExportWriteConfigFailed,
            ExportCopyFileFailed,
            ExportFolderMissing,
            ExportUnreadableEntry,
            ExportCopyFailed,
            ExportPathError,
            ExportInvalidPath,
            ExportCargoSpawnFailed,
            ExportCargoBuildFailed,
            ExportCargoFailed,
        );
    }

    #[test]
    fn constructores_de_los_doce_idiomas() {
        for (i18n, locale) in [
            (I18n::english(), Locale::English),
            (I18n::spanish(), Locale::Spanish),
            (I18n::portuguese(), Locale::Pt),
            (I18n::french(), Locale::Fr),
            (I18n::italian(), Locale::It),
            (I18n::german(), Locale::De),
            (I18n::polish(), Locale::Pl),
            (I18n::russian(), Locale::Ru),
            (I18n::japanese(), Locale::Ja),
            (I18n::chinese_simplified(), Locale::ZhHans),
            (I18n::chinese_traditional(), Locale::ZhHant),
            (I18n::korean(), Locale::Ko),
        ] {
            assert_eq!(i18n.locale(), locale);
            assert_eq!(i18n, I18n::new(locale));
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_espanol() {
        let i18n = I18n::spanish();
        for key in TextKey::ALL {
            assert!(
                !i18n.t(key).is_empty(),
                "la clave {key:?} no tiene texto en español"
            );
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_ingles() {
        let i18n = I18n::english();
        for key in TextKey::ALL {
            assert!(
                !i18n.t(key).is_empty(),
                "la clave {key:?} no tiene texto en inglés"
            );
        }
    }

    #[test]
    fn el_idioma_nativo_es_ingles() {
        assert_eq!(Locale::default(), Locale::English);
        assert_eq!(I18n::default().locale(), Locale::English);
        assert_eq!(Locale::English.code(), "en");
        let i18n = I18n::default();
        assert_eq!(i18n.t(TextKey::Hierarchy), "Hierarchy");
        assert_eq!(i18n.t(TextKey::NoSelection), "Nothing selected");
        assert_eq!(i18n.t(TextKey::UnnamedEntity), "Unnamed");
        // El español sigue disponible como segundo idioma.
        assert_eq!(I18n::spanish().t(TextKey::Hierarchy), "Jerarquía");
        // El código guardado en preferencias vuelve al Locale.
        assert_eq!(Locale::from_code("es"), Some(Locale::Spanish));
        assert_eq!(Locale::from_code(" EN "), Some(Locale::English));
        assert_eq!(Locale::from_code("fr"), Some(Locale::Fr));
    }

    #[test]
    fn text_key_names_resolve_and_fall_back_to_text() {
        let i18n = I18n::spanish();
        assert_eq!(TextKey::from_name("Hierarchy"), Some(TextKey::Hierarchy));
        assert_eq!(TextKey::from_name("NoExiste"), None);
        assert_eq!(i18n.t_key_name("Viewport"), Some("Viewport"));
        assert_eq!(i18n.resolve_text("hola", "Hierarchy"), "Jerarquía");
        assert_eq!(i18n.resolve_text("hola", ""), "hola");
        assert_eq!(i18n.resolve_text("hola", "NoExiste"), "hola");
        assert_eq!(
            i18n.format(TextKey::TerminalUnknownCommand, &[("command", "foo")]),
            "comando desconocido: foo"
        );
        assert_eq!(
            I18n::english().format(
                TextKey::ExportCreateFailed,
                &[("path", "out"), ("error", "boom")]
            ),
            "could not create out: boom"
        );
    }

    #[test]
    fn version_visible_sin_parche_cero() {
        assert_eq!(display_version("0.9.0-beta"), "0.9-beta");
        assert_eq!(display_version("0.9.0"), "0.9");
        assert_eq!(display_version("1.0.0"), "1.0");
        // Un parche real no se toca.
        assert_eq!(display_version("0.9.1-beta"), "0.9.1-beta");
        assert_eq!(display_version("1.2.3"), "1.2.3");
    }

    #[test]
    fn titulos_de_panel_en_espanol() {
        let i18n = I18n::spanish();
        assert_eq!(i18n.locale(), Locale::Spanish);
        assert_eq!(Locale::Spanish.code(), "es");
        assert_eq!(i18n.t(TextKey::Hierarchy), "Jerarquía");
        assert_eq!(i18n.t(TextKey::Explorer), "Explorador");
        assert_eq!(i18n.t(TextKey::Components), "Componentes");
        assert_eq!(i18n.t(TextKey::Viewport), "Viewport");
        assert_eq!(i18n.t(TextKey::UnnamedEntity), "Sin nombre");
        assert_eq!(
            i18n.t(TextKey::HierarchySelectedHidden),
            "Contiene la selección"
        );
        assert_eq!(
            i18n.t(TextKey::ToolScaleUnavailable),
            "Escalar no aplica a este tipo de entidad"
        );
    }

    #[test]
    fn claves_de_panel_distintas() {
        let i18n = I18n::spanish();
        let panels = [
            i18n.t(TextKey::Hierarchy),
            i18n.t(TextKey::Explorer),
            i18n.t(TextKey::Components),
            i18n.t(TextKey::Viewport),
        ];
        for (index, title) in panels.iter().enumerate() {
            assert!(
                !panels[..index].contains(title),
                "el título {title:?} se repite entre paneles"
            );
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_portugues() {
        let i18n = I18n::portuguese();
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "pt: {key:?}");
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_frances() {
        let i18n = I18n::french();
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "fr: {key:?}");
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_italiano() {
        let i18n = I18n::italian();
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "it: {key:?}");
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_aleman() {
        let i18n = I18n::german();
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "de: {key:?}");
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_polaco() {
        let i18n = I18n::polish();
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "pl: {key:?}");
        }
    }

    fn placeholders(text: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            rest = &rest[start + 1..];
            if let Some(end) = rest.find('}') {
                found.push(rest[..end].to_string());
                rest = &rest[end + 1..];
            } else {
                break;
            }
        }
        found.sort();
        found
    }

    #[test]
    fn traducciones_europeas_conservan_placeholders_y_no_estan_vacias() {
        let en = I18n::english();
        for (code, i18n) in [
            ("pt", I18n::portuguese()),
            ("fr", I18n::french()),
            ("it", I18n::italian()),
            ("de", I18n::german()),
            ("pl", I18n::polish()),
        ] {
            for key in TextKey::ALL {
                let text = i18n.t(key);
                assert!(
                    !text.trim().is_empty(),
                    "{code}: la clave {key:?} está vacía"
                );
                assert_eq!(
                    placeholders(text),
                    placeholders(en.t(key)),
                    "{code}: la clave {key:?} no conserva los marcadores de english: {text:?}"
                );
            }
        }
    }

    #[test]
    fn todas_las_claves_tienen_texto_en_ruso() {
        let i18n = I18n::new(Locale::Ru);
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "ru: {key:?}");
        }
    }
    #[test]
    fn todas_las_claves_tienen_texto_en_japones() {
        let i18n = I18n::new(Locale::Ja);
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "ja: {key:?}");
        }
    }
    #[test]
    fn todas_las_claves_tienen_texto_en_chino_simplificado() {
        let i18n = I18n::new(Locale::ZhHans);
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "zh-Hans: {key:?}");
        }
    }
    #[test]
    fn todas_las_claves_tienen_texto_en_chino_tradicional() {
        let i18n = I18n::new(Locale::ZhHant);
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "zh-Hant: {key:?}");
        }
    }
    #[test]
    fn todas_las_claves_tienen_texto_en_coreano() {
        let i18n = I18n::new(Locale::Ko);
        for key in TextKey::ALL {
            assert!(!i18n.t(key).is_empty(), "ko: {key:?}");
        }
    }

    #[test]
    fn todos_los_idiomas_son_distintos_del_ingles() {
        let en = I18n::english();
        for locale in Locale::ALL {
            if locale == Locale::English {
                continue;
            }
            let i18n = I18n::new(locale);
            for key in TextKey::ALL {
                if en.t(key) == I18n::spanish().t(key) {
                    continue;
                }
                assert!(i18n.t(key) != en.t(key), "{:?}: {key:?}", locale);
            }
        }
    }

    fn has_range(s: &str, lo: u32, hi: u32) -> bool {
        s.chars().any(|c| (c as u32) >= lo && (c as u32) <= hi)
    }

    #[test]
    fn idiomas_nativos_tienen_caracteres_propios() {
        let ru = I18n::new(Locale::Ru);
        let ja = I18n::new(Locale::Ja);
        let zh = I18n::new(Locale::ZhHans);
        let zht = I18n::new(Locale::ZhHant);
        let ko = I18n::new(Locale::Ko);
        assert!(has_range(ru.t(TextKey::Hierarchy), 0x0400, 0x04FF));
        assert!(
            has_range(ja.t(TextKey::Hierarchy), 0x3040, 0x30FF)
                || has_range(ja.t(TextKey::Hierarchy), 0x4E00, 0x9FFF)
        );
        assert!(has_range(zh.t(TextKey::Hierarchy), 0x4E00, 0x9FFF));
        assert!(has_range(zht.t(TextKey::Hierarchy), 0x4E00, 0x9FFF));
        assert!(has_range(ko.t(TextKey::Hierarchy), 0xAC00, 0xD7AF));
        for key in [
            TextKey::Hierarchy,
            TextKey::Components,
            TextKey::Viewport,
            TextKey::Console,
            TextKey::Export,
            TextKey::Preferences,
        ] {
            for i18n in [&ru, &ja, &zh, &zht, &ko] {
                assert!(i18n.t(key) != I18n::spanish().t(key));
                assert!(i18n.t(key) != I18n::english().t(key));
            }
        }
    }
}
