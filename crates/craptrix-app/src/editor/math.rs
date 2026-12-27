//! Sums typed into number fields, such as `20/2` or `(60 + 5) * 1.5`.

/// Works out a sum, or nothing if it isn't one.
pub fn evaluate(text: &str) -> Option<f64> {
    let text: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '−' | '–' => '-',
            '×' | 'x' | 'X' => '*',
            '÷' => '/',
            c => c,
        })
        .collect();
    let mut sum = Sum { text: &text, at: 0 };
    let value = sum.terms(0)?;
    (sum.at == text.len() && value.is_finite()).then_some(value)
}

/// More brackets and signs than this are a mistake, and would use up the stack.
const DEEPEST: usize = 50;

struct Sum<'a> {
    text: &'a [char],
    at: usize,
}

impl Sum<'_> {
    /// Moves on past the next character if it is one of these.
    fn take(&mut self, any: &[char]) -> Option<char> {
        let next = self.text.get(self.at).filter(|c| any.contains(c))?;
        self.at += 1;
        Some(*next)
    }

    fn terms(&mut self, depth: usize) -> Option<f64> {
        let mut value = self.factors(depth)?;
        while let Some(sign) = self.take(&['+', '-']) {
            let next = self.factors(depth)?;
            value += if sign == '+' { next } else { -next };
        }
        Some(value)
    }

    fn factors(&mut self, depth: usize) -> Option<f64> {
        let mut value = self.value(depth)?;
        while let Some(sign) = self.take(&['*', '/']) {
            let next = self.value(depth)?;
            value = if sign == '*' {
                value * next
            } else {
                value / next
            };
        }
        Some(value)
    }

    fn value(&mut self, depth: usize) -> Option<f64> {
        if depth > DEEPEST {
            return None;
        }
        if let Some(sign) = self.take(&['+', '-']) {
            let value = self.value(depth + 1)?;
            return Some(if sign == '+' { value } else { -value });
        }
        if self.take(&['(']).is_some() {
            let value = self.terms(depth + 1)?;
            self.take(&[')'])?;
            return Some(value);
        }
        let rest = &self.text[self.at..];
        let is_digit = |c: &&char| c.is_ascii_digit() || **c == '.';
        let digits: String = rest.iter().take_while(is_digit).collect();
        self.at += digits.len();
        digits.parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::evaluate;

    #[test]
    fn does_sums() {
        for (text, value) in [
            ("12", 12.0),
            ("-1.5", -1.5),
            (".5", 0.5),
            ("20/2", 10.0),
            ("20-5", 15.0),
            ("60 + 5 * 2", 70.0),
            ("(60+5)*2", 130.0),
            ("10-4-3", 3.0),
            ("2*-3", -6.0),
            ("3x4", 12.0),
            ("9 ÷ 3 − 1", 2.0),
        ] {
            assert_eq!(evaluate(text), Some(value), "{text}");
        }
    }

    #[test]
    fn leaves_the_rest_alone() {
        for text in [
            "", "abc", "20/", "*2", "1/0", "(1+2", "1+2)", "1.2.3", "5 5m",
        ] {
            assert_eq!(evaluate(text), None, "{text}");
        }
        assert_eq!(evaluate(&"(".repeat(100_000)), None);
        assert_eq!(evaluate(&"-".repeat(100_000)), None);
    }
}
