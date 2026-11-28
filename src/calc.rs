//! Calculadora mínima: + - * / % ^ y paréntesis.

pub fn eval(s: &str) -> Option<f64> {
    let c: Vec<char> = s.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = P { c, i: 0 };
    let v = p.expr()?;
    if p.i != p.c.len() || !v.is_finite() {
        return None;
    }
    Some(v)
}

struct P {
    c: Vec<char>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(o) = self.peek() {
            match o {
                '+' => {
                    self.i += 1;
                    v += self.term()?;
                }
                '-' => {
                    self.i += 1;
                    v -= self.term()?;
                }
                _ => break,
            }
        }
        Some(v)
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        while let Some(o) = self.peek() {
            match o {
                '*' => {
                    self.i += 1;
                    v *= self.unary()?;
                }
                '/' => {
                    self.i += 1;
                    v /= self.unary()?;
                }
                '%' => {
                    self.i += 1;
                    v %= self.unary()?;
                }
                _ => break,
            }
        }
        Some(v)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek()? {
            '-' => {
                self.i += 1;
                Some(-self.unary()?)
            }
            '+' => {
                self.i += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.atom()?;
        if self.peek() == Some('^') {
            self.i += 1;
            let e = self.unary()?;
            return Some(base.powf(e));
        }
        Some(base)
    }

    fn atom(&mut self) -> Option<f64> {
        if self.peek()? == '(' {
            self.i += 1;
            let v = self.expr()?;
            if self.peek()? != ')' {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        let start = self.i;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() || ch == '.' {
                self.i += 1;
            } else {
                break;
            }
        }
        if start == self.i {
            return None;
        }
        self.c[start..self.i].iter().collect::<String>().parse().ok()
    }
}

pub fn fmt(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{:.10}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Si el texto parece una operación, devuelve el resultado formateado.
pub fn try_calc(q: &str) -> Option<String> {
    if !q.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    if !q.chars().all(|c| c.is_ascii_digit() || " +-*/^%().,x×÷".contains(c)) {
        return None;
    }
    if !q.chars().any(|c| "+-*/^%x×÷".contains(c)) {
        return None;
    }
    let n: String = q
        .chars()
        .map(|c| match c {
            ',' => '.',
            'x' | '×' => '*',
            '÷' => '/',
            c => c,
        })
        .collect();
    eval(&n).map(fmt)
}
