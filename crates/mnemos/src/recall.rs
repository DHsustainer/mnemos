//! Recall: la búsqueda con memoria de sí misma, y con métricas de lo que cuesta.
//!
//! `hybrid_search_*` es una función pura: misma consulta, mismo resultado. El recall es
//! lo que un agente hace de verdad —recuperar para inyectar en contexto— y añade dos
//! cosas que la búsqueda no debe tener:
//!
//! 1. **Registra el uso.** Lo devuelto suma calor (ver [`crate::tier`]), que es la
//!    señal con la que el sistema aprende qué memorias importan de verdad.
//! 2. **Puede preferir lo que ya estaba en contexto** (`cache_route`), para que el
//!    contexto no se rebaraje entero en cada turno.
//!
//! # Max-rank: preferir lo residente sin renunciar a lo mejor
//!
//! Tomado de `CACHE_ROUTE` de colibrì (a su vez de arXiv:2412.00099), donde decide qué
//! expertos de un MoE atienden un token cuando traerlos de disco cuesta. La regla:
//!
//! - los **top-J** verdaderos entran siempre, pase lo que pase;
//! - los `k - J` huecos restantes se rellenan **prefiriendo lo ya residente** —aquí, lo
//!   que tiene calor— siempre que siga dentro de la ventana **top-M** del ranking real.
//!
//! Fuera de la ventana no se sustituye nada: una memoria fría pero claramente mejor no
//! puede ser desplazada por una caliente mediocre. J acota el daño por arriba (las J
//! mejores son intocables) y M por abajo (nadie entra desde el fondo del ranking).
//!
//! # Por qué esto viene apagado
//!
//! Porque **cambia lo que ve el agente**, y eso es exactamente lo que un motor de memoria
//! no puede cambiar a ciegas. Por eso el recall devuelve [`RecallStats`]: `agree`,
//! `swap_pct` y `kl` miden cuánta calidad se está sacrificando por la estabilidad. Con
//! `cache_route` apagado son, por construcción, acuerdo total y divergencia cero — y hay
//! un test que lo fija. Enciéndelo cuando los números digan que sale a cuenta, no antes.

use crate::store::SemHit;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Suelo de probabilidad para las memorias que el relleno dejó fuera. Sin él la KL sería
/// infinita en cuanto se descarta una sola memoria, que es un número inútil para comparar
/// configuraciones.
const KL_EPSILON: f64 = 1e-6;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecallOptions {
    /// Cuántas memorias devolver.
    pub k: usize,
    /// Activa el relleno max-rank preferente por calor. Apagado = ranking real intacto.
    pub cache_route: bool,
    /// Top-J verdaderos que se conservan siempre (solo aplica con `cache_route`).
    pub j: usize,
    /// Ventana max-rank: nadie entra desde más abajo del puesto M.
    pub m: usize,
    /// Sumar calor a lo devuelto. Se apaga para medir sin contaminar la medición.
    pub touch: bool,
    /// Deja que el modelo de usuario **reordene** lo recuperado (regla 4: solo ordena,
    /// nunca añade ni quita). Apagado por defecto, como todo en esta capa: personalizar
    /// es algo que se pide.
    pub personalize: bool,
}

impl Default for RecallOptions {
    fn default() -> Self {
        Self {
            k: 5,
            cache_route: false,
            // J=2 y M=12 son los valores por defecto de colibrì: bastante margen para que
            // el relleno tenga dónde elegir, sin dejar entrar nada del fondo.
            j: 2,
            m: 12,
            touch: true,
            personalize: false,
        }
    }
}

impl RecallOptions {
    pub fn with_k(k: usize) -> Self {
        Self {
            k,
            ..Default::default()
        }
    }
}

/// Qué le costó al ranking la preferencia por lo residente. Todo se mide contra el
/// **top-k verdadero**: el que habría devuelto la búsqueda sin cache_route.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecallStats {
    /// Puestos devueltos (`min(k, candidatos)`).
    pub slots: usize,
    /// Puestos ocupados por memorias que no estaban en el top-k verdadero.
    pub swaps: usize,
    /// `|elegido ∩ top-k verdadero| / slots`. 1.0 = ranking intacto.
    pub agree: f32,
    /// Divergencia KL de la masa de score: verdadero ‖ elegido. 0.0 = idénticos.
    pub kl: f32,
    /// Cuántas de las devueltas ya tenían calor — el "acierto de caché" del recall.
    pub hot_hits: usize,
}

impl RecallStats {
    /// Fracción de puestos sustituidos, el `swap N%` del original.
    pub fn swap_pct(&self) -> f32 {
        if self.slots == 0 {
            0.0
        } else {
            self.swaps as f32 / self.slots as f32
        }
    }
}

/// Resultado de un recall: lo recuperado y lo que costó recuperarlo así.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recall {
    pub hits: Vec<SemHit>,
    pub stats: RecallStats,
}

/// Aplica el relleno max-rank sobre un ranking ya calculado.
///
/// `ranked` viene ordenado por relevancia real y debe traer al menos `m` candidatos para
/// que la ventana tenga sentido; con menos, la ventana es simplemente todo lo que hay.
/// `is_hot` decide qué se considera residente.
pub fn max_rank_fill(
    ranked: &[SemHit],
    opts: &RecallOptions,
    hot: &HashSet<String>,
) -> Vec<SemHit> {
    let k = opts.k.min(ranked.len());
    if !opts.cache_route || k == 0 {
        return ranked.iter().take(k).cloned().collect();
    }

    let keep = opts.j.min(k);
    let window = opts.m.max(k).min(ranked.len());

    let mut chosen: Vec<SemHit> = ranked[..keep].to_vec();
    // El conjunto de ya-elegidos toma prestado de `ranked`, no de `chosen`: así se puede
    // seguir empujando en `chosen` sin pelearse con el borrow checker.
    let mut taken: HashSet<&str> = ranked[..keep].iter().map(|h| h.id.as_str()).collect();

    // Primera pasada: lo residente dentro de la ventana, en orden de relevancia. El orden
    // de relevancia se respeta dentro de cada pasada, así que entre dos memorias calientes
    // sigue ganando la mejor.
    for h in &ranked[keep..window] {
        if chosen.len() == k {
            break;
        }
        if hot.contains(&h.id) && taken.insert(h.id.as_str()) {
            chosen.push(h.clone());
        }
    }
    // Segunda pasada: rellenar lo que falte con el ranking real. Sin esto, un almacén
    // recién estrenado —donde nada tiene calor— devolvería menos de k memorias.
    for h in &ranked[keep..] {
        if chosen.len() == k {
            break;
        }
        if taken.insert(h.id.as_str()) {
            chosen.push(h.clone());
        }
    }
    chosen
}

/// Compara lo elegido con el top-k que habría salido sin sustituciones.
pub fn stats(ranked: &[SemHit], chosen: &[SemHit], hot: &HashSet<String>) -> RecallStats {
    let slots = chosen.len();
    if slots == 0 {
        return RecallStats::default();
    }
    let truth: Vec<&SemHit> = ranked.iter().take(slots).collect();
    let truth_ids: HashSet<&str> = truth.iter().map(|h| h.id.as_str()).collect();

    let kept = chosen
        .iter()
        .filter(|h| truth_ids.contains(h.id.as_str()))
        .count();

    RecallStats {
        slots,
        swaps: slots - kept,
        agree: kept as f32 / slots as f32,
        kl: mass_kl(&truth, chosen),
        hot_hits: chosen.iter().filter(|h| hot.contains(&h.id)).count(),
    }
}

/// KL(verdadero ‖ elegido) sobre la masa de score del top-k verdadero.
///
/// Cada memoria del top-k verdadero aporta `p_i = score_i / Σscore`. En la distribución
/// elegida conserva su masa si sobrevivió y cae a [`KL_EPSILON`] si no. Es una cota
/// práctica, no la divergencia exacta de un modelo probabilístico: sirve para comparar
/// configuraciones entre sí —más KL, más se apartó el ranking— no como magnitud absoluta.
///
/// Los scores son RRF (siempre positivos) o coseno, que puede ser negativo; se desplazan
/// para que la masa sea no negativa antes de normalizar.
fn mass_kl(truth: &[&SemHit], chosen: &[SemHit]) -> f32 {
    if truth.is_empty() {
        return 0.0;
    }
    let chosen_ids: HashSet<&str> = chosen.iter().map(|h| h.id.as_str()).collect();

    let min = truth.iter().map(|h| h.score).fold(f32::INFINITY, f32::min);
    let shift = if min < 0.0 { -min } else { 0.0 };
    let mass: Vec<f64> = truth.iter().map(|h| (h.score + shift) as f64).collect();
    let total: f64 = mass.iter().sum();
    if total <= 0.0 {
        return 0.0;
    }

    // La masa que sobrevive se renormaliza sobre sí misma: sin esto, descartar una
    // memoria dejaría la distribución elegida sin sumar 1 y la KL saldría negativa.
    let kept: f64 = truth
        .iter()
        .zip(&mass)
        .filter(|(h, _)| chosen_ids.contains(h.id.as_str()))
        .map(|(_, m)| m)
        .sum();

    let mut kl = 0.0f64;
    for (h, m) in truth.iter().zip(&mass) {
        let p = m / total;
        if p <= 0.0 {
            continue;
        }
        let q = if chosen_ids.contains(h.id.as_str()) && kept > 0.0 {
            m / kept
        } else {
            KL_EPSILON
        };
        kl += p * (p / q).ln();
    }
    kl.max(0.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: &str, score: f32) -> SemHit {
        SemHit {
            id: id.into(),
            text: format!("texto {id}"),
            payload: None,
            score,
            source_agent: String::new(),
            source_session: None,
            trust_level: 0.0,
        }
    }

    fn ranked() -> Vec<SemHit> {
        (0..12)
            .map(|i| hit(&format!("r{i}"), 1.0 - i as f32 * 0.05))
            .collect()
    }

    fn hot(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    /// Apagado significa apagado: el ranking sale intacto aunque haya memorias calientes
    /// esperando abajo. Es la promesa que hace que activar la opción sea una decisión y
    /// no un efecto secundario.
    #[test]
    fn disabled_returns_the_true_ranking() {
        let r = ranked();
        let opts = RecallOptions::with_k(5);
        let chosen = max_rank_fill(&r, &opts, &hot(&["r9", "r10"]));

        let ids: Vec<&str> = chosen.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["r0", "r1", "r2", "r3", "r4"]);

        let s = stats(&r, &chosen, &HashSet::new());
        assert_eq!(s.agree, 1.0);
        assert_eq!(s.swaps, 0);
        assert_eq!(s.kl, 0.0, "sin sustituciones no hay divergencia");
    }

    /// Con cache_route, lo caliente dentro de la ventana adelanta a lo frío — pero solo
    /// en los huecos que quedan tras los top-J.
    #[test]
    fn hot_entries_fill_the_slots_after_j() {
        let r = ranked();
        let opts = RecallOptions {
            k: 5,
            cache_route: true,
            j: 2,
            m: 12,
            touch: false,
            personalize: false,
        };
        let chosen = max_rank_fill(&r, &opts, &hot(&["r7", "r9"]));

        let ids: Vec<&str> = chosen.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            ["r0", "r1", "r7", "r9", "r2"],
            "J=2 intactos, luego lo caliente, luego el relleno por ranking"
        );
    }

    /// La garantía dura: los J mejores no se tocan nunca, por muy caliente que esté el
    /// resto. Es lo que impide que la optimización se coma la mejor respuesta.
    #[test]
    fn top_j_is_never_displaced() {
        let r = ranked();
        let opts = RecallOptions {
            k: 3,
            cache_route: true,
            j: 2,
            m: 12,
            touch: false,
            personalize: false,
        };
        // Todo el mundo caliente menos los dos primeros.
        let all_hot = hot(&["r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11"]);
        let chosen = max_rank_fill(&r, &opts, &all_hot);
        assert_eq!(chosen[0].id, "r0");
        assert_eq!(chosen[1].id, "r1");
    }

    /// Nadie entra desde fuera de la ventana M, por caliente que esté: es la cota que
    /// impide que una memoria mediocre se cuele por ser popular.
    #[test]
    fn nothing_enters_from_outside_the_window() {
        let r = ranked();
        let opts = RecallOptions {
            k: 4,
            cache_route: true,
            j: 1,
            m: 5,
            touch: false,
            personalize: false,
        };
        let chosen = max_rank_fill(&r, &opts, &hot(&["r10", "r11"]));
        let ids: Vec<&str> = chosen.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["r0", "r1", "r2", "r3"], "r10/r11 quedan fuera de M=5");
    }

    /// Un almacén sin calor —recién instalado— debe devolver k memorias igual, no menos.
    #[test]
    fn cold_store_still_returns_k() {
        let r = ranked();
        let opts = RecallOptions {
            k: 5,
            cache_route: true,
            j: 2,
            m: 12,
            touch: false,
            personalize: false,
        };
        let chosen = max_rank_fill(&r, &opts, &HashSet::new());
        let ids: Vec<&str> = chosen.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["r0", "r1", "r2", "r3", "r4"]);
    }

    /// Menos candidatos que k: se devuelve lo que hay, sin repetir ni inventar.
    #[test]
    fn fewer_candidates_than_k() {
        let r = vec![hit("a", 0.9), hit("b", 0.5)];
        let opts = RecallOptions {
            k: 5,
            cache_route: true,
            j: 2,
            m: 12,
            touch: false,
            personalize: false,
        };
        let chosen = max_rank_fill(&r, &opts, &hot(&["b"]));
        assert_eq!(chosen.len(), 2);
        let s = stats(&r, &chosen, &hot(&["b"]));
        assert_eq!(s.slots, 2);
        assert_eq!(s.agree, 1.0);
    }

    /// La KL crece con el daño: sustituir la mejor memoria disponible tiene que salir
    /// más caro que sustituir la última del top-k.
    #[test]
    fn kl_grows_with_the_damage() {
        let r = ranked();
        let truth: Vec<&SemHit> = r.iter().take(5).collect();

        let mut drop_last = r[..5].to_vec();
        drop_last[4] = r[9].clone();
        let mut drop_second = r[..5].to_vec();
        drop_second[1] = r[9].clone();

        let cheap = mass_kl(&truth, &drop_last);
        let costly = mass_kl(&truth, &drop_second);
        assert!(cheap > 0.0, "descartar algo del top-k no puede ser gratis");
        assert!(
            costly > cheap,
            "perder el #2 ({costly}) debe costar más que perder el #5 ({cheap})"
        );
    }

    /// Las estadísticas cuentan sustituciones, no reordenaciones: el mismo conjunto en
    /// otro orden sigue siendo acuerdo total.
    #[test]
    fn reordering_is_not_a_swap() {
        let r = ranked();
        let mut shuffled = r[..5].to_vec();
        shuffled.reverse();
        let s = stats(&r, &shuffled, &HashSet::new());
        assert_eq!(s.agree, 1.0);
        assert_eq!(s.swaps, 0);
        assert_eq!(s.kl, 0.0);
    }

    #[test]
    fn hot_hits_count_the_cache_hits() {
        let r = ranked();
        let opts = RecallOptions {
            k: 5,
            cache_route: true,
            j: 2,
            m: 12,
            touch: false,
            personalize: false,
        };
        let h = hot(&["r7", "r9"]);
        let chosen = max_rank_fill(&r, &opts, &h);
        assert_eq!(stats(&r, &chosen, &h).hot_hits, 2);
    }
}

/// Por encima de esto, un resultado de recall se recorta a un fragmento.
pub const EXCERPT_CHARS: usize = 700;

/// Palabras que están en cualquier párrafo y no dicen dónde está la respuesta.
const STOPWORDS: &[&str] = &[
    "que", "qué", "los", "las", "del", "con", "para", "por", "una", "uno", "como", "cómo", "donde",
    "dónde", "cual", "cuál", "cuando", "cuándo", "esta", "este", "está", "son", "sus", "les",
    "hay", "the", "and", "for", "with", "what", "where", "which", "how", "are", "was", "puede",
    "pueden", "debe", "sobre", "entre", "desde", "hasta",
];

/// Recorta `text` a la ventana de `budget` caracteres que más palabras de la consulta
/// contiene.
///
/// Los documentos del segundo cerebro se guardan como un hecho cuyo objeto es el fichero
/// entero, y el recall los devolvía tal cual: medido con `mnemos exam` sobre la memoria
/// real, **~34 000 tokens por búsqueda** de media. Un agente que consultaba su memoria
/// pagaba eso cada vez. Lo que necesita es el párrafo que responde, y de dónde sale para
/// abrir el resto si le hace falta: por eso se conserva siempre la cabecera hasta
/// ` content ` (`file://<ruta> content`), que dice qué fichero es.
///
/// Textos cortos salen intactos. Sin ninguna palabra de la consulta dentro, se queda el
/// principio, que en un documento suele ser el título y el resumen.
pub fn excerpt(text: &str, query: &str, budget: usize) -> String {
    if text.chars().count() <= budget {
        return text.to_string();
    }
    let (head, body) = match text.find(" content ") {
        Some(i) if text.starts_with("file://") => text.split_at(i + " content ".len()),
        _ => ("", text),
    };
    let chars: Vec<char> = body.chars().collect();
    // Minúsculas carácter a carácter, quedándose con el primero: así cada índice de
    // `lower` corresponde al mismo índice de `chars`.
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let words: Vec<Vec<char>> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .map(str::to_lowercase)
        .filter(|w| !STOPWORDS.contains(&w.as_str()))
        .map(|w| w.chars().collect())
        .collect();

    // Dónde aparece cada palabra.
    let mut hits: Vec<(usize, usize)> = Vec::new(); // (posición, palabra)
    for (wi, w) in words.iter().enumerate() {
        if w.is_empty() || w.len() > lower.len() {
            continue;
        }
        for start in 0..=lower.len() - w.len() {
            if lower[start..start + w.len()] == w[..] {
                hits.push((start, wi));
            }
        }
    }
    hits.sort_unstable();

    // La ventana que empieza un poco antes de alguna aparición y cubre más palabras
    // distintas; en empate, más apariciones.
    let lead = budget / 5;
    let mut best_start = 0usize;
    let mut best = (0usize, 0usize);
    for &(pos, _) in &hits {
        let start = pos.saturating_sub(lead);
        let end = start + budget;
        let inside: Vec<usize> = hits
            .iter()
            .filter(|(p, _)| *p >= start && *p < end)
            .map(|(_, w)| *w)
            .collect();
        let mut distinct = inside.clone();
        distinct.sort_unstable();
        distinct.dedup();
        let score = (distinct.len(), inside.len());
        if score > best {
            best = score;
            best_start = start;
        }
    }

    // Ajustar a límites de palabra para no cortar a la mitad.
    let mut start = best_start.min(chars.len());
    while start > 0 && !chars[start - 1].is_whitespace() && best_start - start < 40 {
        start -= 1;
    }
    let mut end = (start + budget).min(chars.len());
    while end < chars.len() && !chars[end].is_whitespace() && end - start < budget + 40 {
        end += 1;
    }
    let piece: String = chars[start..end].iter().collect();
    format!(
        "{head}{}{}{}",
        if start > 0 { "… " } else { "" },
        piece.trim(),
        if end < chars.len() { " …" } else { "" }
    )
}

#[cfg(test)]
mod excerpt_tests {
    use super::*;

    #[test]
    fn short_text_is_untouched() {
        assert_eq!(excerpt("usuario usa Rust", "rust", 700), "usuario usa Rust");
    }

    #[test]
    fn a_document_keeps_its_path_and_the_part_that_answers() {
        let body = format!(
            "{} Aurora de producción corre en el clúster k3s desde la unificación. {}",
            "relleno ".repeat(500),
            "más relleno ".repeat(500)
        );
        let text = format!("file:///docs/infra.md content {body}");
        let out = excerpt(&text, "¿Dónde corre Aurora en producción?", 300);
        assert!(out.starts_with("file:///docs/infra.md content "), "{out}");
        assert!(
            out.contains("Aurora de producción corre en el clúster k3s"),
            "{out}"
        );
        assert!(
            out.chars().count() < 450,
            "{} caracteres",
            out.chars().count()
        );
        assert!(out.contains("… ") && out.ends_with(" …"));
    }

    #[test]
    fn the_window_with_more_distinct_words_wins() {
        let text = format!(
            "aurora {} aurora k3s producción {}",
            "x ".repeat(800),
            "y ".repeat(800)
        );
        let out = excerpt(&text, "aurora k3s producción", 100);
        assert!(out.contains("aurora k3s producción"), "{out}");
    }

    #[test]
    fn without_matches_it_keeps_the_beginning() {
        let text = format!("# Título del documento\n{}", "texto ".repeat(500));
        let out = excerpt(&text, "nada que coincida", 200);
        assert!(out.starts_with("# Título del documento"));
        assert!(out.chars().count() <= 260);
    }

    #[test]
    fn non_ascii_text_is_never_split_inside_a_character() {
        let text = "ñandú ".repeat(400) + "Medellín";
        let out = excerpt(&text, "medellín", 100);
        assert!(out.contains("Medellín"), "{out}");
    }
}
