/// Una riga pronta da disegnare: i tab diventano spazi e gli offset si convertono
/// tra testo reale e testo mostrato.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayLine {
    pub text: String,
    /// Per ogni tab: (byte nel testo reale, byte nel testo mostrato, larghezza).
    tabs: Vec<(usize, usize, usize)>,
}

impl DisplayLine {
    pub fn new(line: &str, tab_width: usize) -> Self {
        let mut text = String::with_capacity(line.len());
        let mut tabs = Vec::new();
        let mut column = 0;
        for (offset, ch) in line.char_indices() {
            if ch == '\t' {
                let width = tab_width - column % tab_width;
                tabs.push((offset, text.len(), width));
                text.extend(std::iter::repeat_n(' ', width));
                column += width;
            } else {
                text.push(ch);
                column += 1;
            }
        }
        Self { text, tabs }
    }

    pub fn to_display(&self, offset: usize) -> usize {
        let extra: usize = self
            .tabs
            .iter()
            .take_while(|(real, _, _)| *real < offset)
            .map(|(_, _, width)| width - 1)
            .sum();
        offset + extra
    }

    /// Un punto dentro un tab va al bordo più vicino.
    pub fn from_display(&self, display: usize) -> usize {
        let mut extra = 0;
        for &(real, shown, width) in &self.tabs {
            if display <= shown {
                break;
            }
            if display < shown + width {
                return if (display - shown) * 2 < width {
                    real
                } else {
                    real + 1
                };
            }
            extra += width - 1;
        }
        display - extra
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_expand_to_stops_and_offsets_round_trip() {
        let line = DisplayLine::new("a\tè\tb", 4);
        assert_eq!(line.text, "a   è   b");
        for (offset, _) in "a\tè\tb".char_indices().chain([(6, ' ')]) {
            assert_eq!(line.from_display(line.to_display(offset)), offset);
        }
    }

    #[test]
    fn click_inside_tab_snaps_to_nearest_edge() {
        let line = DisplayLine::new("\tx", 4);
        assert_eq!(line.from_display(1), 0);
        assert_eq!(line.from_display(3), 1);
    }
}
