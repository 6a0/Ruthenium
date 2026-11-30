//! Vanilla's layouts (`client/gui/layouts`): `GridLayout` and the `LinearLayout` that
//! wraps one, `FrameLayout`, `HeaderAndFooterLayout`, and the cells' padding and
//! alignment (`LayoutSettings`, `AbstractLayout.AbstractChildWrapper`), with their
//! integer and float rounding. Leaves are widgets of a known size, numbered; arranging a
//! tree gives each leaf its place.

/// `Mth.lerp` of floats.
fn lerp(t: f32, a: f32, b: f32) -> f32 {
    a + t * (b - a)
}

/// `LayoutSettings.LayoutSettingsImpl`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Cell {
    pub pad: [i32; 4],
    pub align: [f32; 2],
}

impl Cell {
    pub const LEFT_TOP: Cell = Cell {
        pad: [0; 4],
        align: [0.0, 0.0],
    };
    pub const CENTRE: Cell = Cell {
        pad: [0; 4],
        align: [0.5, 0.5],
    };

    pub fn align(x: f32, y: f32) -> Cell {
        Cell {
            pad: [0; 4],
            align: [x, y],
        }
    }

    pub fn pad_top(mut self, top: i32) -> Cell {
        self.pad[1] = top;
        self
    }

    /// `AbstractChildWrapper.setX`: the offset in `available` (truncated).
    fn x(&self, available: i32, width: i32) -> i32 {
        let least = self.pad[0] as f32;
        let most = (available - width - self.pad[2]) as f32;
        lerp(self.align[0], least, most) as i32
    }

    /// `AbstractChildWrapper.setY`: the offset in `available` (`Math.round`).
    fn y(&self, available: i32, height: i32) -> i32 {
        let least = self.pad[1] as f32;
        let most = (available - height - self.pad[3]) as f32;
        java_round(lerp(self.align[1], least, most))
    }
}

/// `Math.round(float)`: half up.
pub fn java_round(v: f32) -> i32 {
    (v + 0.5).floor() as i32
}

/// A layout element.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// A widget: its number and size.
    Leaf {
        id: usize,
        w: i32,
        h: i32,
    },
    Grid(Grid),
    /// `ScrollableLayout` of a vertical content: as wide as it with the scroll bar's
    /// room on both sides (`ReserveStrategy.BOTH`), as high as it up to `max_height`.
    Scroll(Box<Scroll>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scroll {
    pub content: Node,
    pub max_height: i32,
    /// The scroll bar's room on each side (`scrollbarSpacing` and its width).
    pub reserve: i32,
    /// Where the container is, once arranged.
    pub x: i32,
    pub y: i32,
    pub h: i32,
}

/// `GridLayout` (and `LinearLayout`, a grid of one row or column).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Grid {
    pub children: Vec<GridChild>,
    pub row_spacing: i32,
    pub column_spacing: i32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GridChild {
    pub node: Node,
    pub row: usize,
    pub column: usize,
    pub rows: usize,
    pub columns: usize,
    pub cell: Cell,
}

impl Grid {
    /// `LinearLayout.vertical().spacing(s)`.
    pub fn vertical(spacing: i32) -> Grid {
        Grid {
            row_spacing: spacing,
            ..Grid::default()
        }
    }

    /// `LinearLayout.horizontal().spacing(s)`.
    pub fn horizontal(spacing: i32) -> Grid {
        Grid {
            column_spacing: spacing,
            ..Grid::default()
        }
    }

    /// The next child of a vertical linear layout.
    pub fn push_row(&mut self, node: Node, cell: Cell) {
        let row = self.children.len();
        self.add(node, row, 0, 1, 1, cell);
    }

    /// The next child of a horizontal linear layout.
    pub fn push_column(&mut self, node: Node, cell: Cell) {
        let column = self.children.len();
        self.add(node, 0, column, 1, 1, cell);
    }

    pub fn add(
        &mut self,
        node: Node,
        row: usize,
        column: usize,
        rows: usize,
        columns: usize,
        cell: Cell,
    ) {
        self.children.push(GridChild {
            node,
            row,
            column,
            rows,
            columns,
            cell,
        });
    }
}

/// `util/Divisor`: `total` in `parts` whole parts (Java's division), each part one more
/// whenever the remainders summed so far reach a whole.
fn divide(total: i32, parts: usize) -> Vec<i32> {
    let parts = parts.max(1) as i32;
    let (q, m) = (total / parts, total % parts);
    let mut sum = 0;
    (0..parts)
        .map(|_| {
            sum += m;
            if sum >= parts {
                sum -= parts;
                q + 1
            } else {
                q
            }
        })
        .collect()
}

impl Node {
    pub fn width(&self) -> i32 {
        match self {
            Node::Leaf { w, .. } => *w,
            Node::Grid(g) => g.w,
            Node::Scroll(s) => s.content.width() + 2 * s.reserve,
        }
    }

    pub fn height(&self) -> i32 {
        match self {
            Node::Leaf { h, .. } => *h,
            Node::Grid(g) => g.h,
            Node::Scroll(s) => s.h,
        }
    }

    /// Arranges the tree from its leaves up (`Layout.arrangeElements`), at (0, 0);
    /// `place` then moves it.
    pub fn arrange(&mut self, places: &mut [[i32; 2]]) {
        match self {
            Node::Leaf { .. } => {}
            Node::Scroll(s) => {
                s.content.arrange(places);
                // (`setMaxHeight` after: as high as the content, up to the maximum.)
                s.h = s.content.height().min(s.max_height);
            }
            Node::Grid(g) => {
                for c in &mut g.children {
                    c.node.arrange(places);
                }
                let max_row = g
                    .children
                    .iter()
                    .map(|c| c.row + c.rows - 1)
                    .max()
                    .unwrap_or(0);
                let max_col = g
                    .children
                    .iter()
                    .map(|c| c.column + c.columns - 1)
                    .max()
                    .unwrap_or(0);
                let mut col_w = vec![0; max_col + 1];
                let mut row_h = vec![0; max_row + 1];
                for c in &g.children {
                    let h = c.node.height() + c.cell.pad[1] + c.cell.pad[3]
                        - (c.rows as i32 - 1) * g.row_spacing;
                    for (i, part) in divide(h, c.rows).into_iter().enumerate() {
                        row_h[c.row + i] = row_h[c.row + i].max(part);
                    }
                    let w = c.node.width() + c.cell.pad[0] + c.cell.pad[2]
                        - (c.columns as i32 - 1) * g.column_spacing;
                    for (i, part) in divide(w, c.columns).into_iter().enumerate() {
                        col_w[c.column + i] = col_w[c.column + i].max(part);
                    }
                }
                let mut col_x = vec![0; max_col + 1];
                for i in 1..=max_col {
                    col_x[i] = col_x[i - 1] + col_w[i - 1] + g.column_spacing;
                }
                let mut row_y = vec![0; max_row + 1];
                for i in 1..=max_row {
                    row_y[i] = row_y[i - 1] + row_h[i - 1] + g.row_spacing;
                }
                let (gx, gy) = (g.x, g.y);
                for c in &mut g.children {
                    let avail_w: i32 = col_w[c.column..c.column + c.columns].iter().sum::<i32>()
                        + g.column_spacing * (c.columns as i32 - 1);
                    let avail_h: i32 = row_h[c.row..c.row + c.rows].iter().sum::<i32>()
                        + g.row_spacing * (c.rows as i32 - 1);
                    let x = gx + col_x[c.column] + c.cell.x(avail_w, c.node.width());
                    let y = gy + row_y[c.row] + c.cell.y(avail_h, c.node.height());
                    c.node.set_x(x, places);
                    c.node.set_y(y, places);
                }
                g.w = col_x[max_col] + col_w[max_col];
                g.h = row_y[max_row] + row_h[max_row];
                if g.children.is_empty() {
                    (g.w, g.h) = (0, 0);
                }
            }
        }
    }

    pub fn x(&self, places: &[[i32; 2]]) -> i32 {
        match self {
            Node::Leaf { id, .. } => places[*id][0],
            Node::Grid(g) => g.x,
            Node::Scroll(s) => s.x,
        }
    }

    pub fn y(&self, places: &[[i32; 2]]) -> i32 {
        match self {
            Node::Leaf { id, .. } => places[*id][1],
            Node::Grid(g) => g.y,
            Node::Scroll(s) => s.y,
        }
    }

    /// `setX`: a layout moves its children with it (`AbstractLayout.setX`); a scroll
    /// container puts its content past the bar's room.
    pub fn set_x(&mut self, x: i32, places: &mut [[i32; 2]]) {
        match self {
            Node::Leaf { id, .. } => places[*id][0] = x,
            Node::Grid(g) => {
                let dx = x - g.x;
                for c in &mut g.children {
                    let cx = c.node.x(places);
                    c.node.set_x(cx + dx, places);
                }
                g.x = x;
            }
            Node::Scroll(s) => {
                s.x = x;
                s.content.set_x(x + s.reserve, places);
            }
        }
    }

    /// `setY` (a scroll container's content at its top, as if not scrolled).
    pub fn set_y(&mut self, y: i32, places: &mut [[i32; 2]]) {
        match self {
            Node::Leaf { id, .. } => places[*id][1] = y,
            Node::Grid(g) => {
                let dy = y - g.y;
                for c in &mut g.children {
                    let cy = c.node.y(places);
                    c.node.set_y(cy + dy, places);
                }
                g.y = y;
            }
            Node::Scroll(s) => {
                s.y = y;
                s.content.set_y(y, places);
            }
        }
    }

    /// Every leaf's number, in the order vanilla visits widgets.
    pub fn leaves(&self, out: &mut Vec<usize>) {
        match self {
            Node::Leaf { id, .. } => out.push(*id),
            Node::Grid(g) => g.children.iter().for_each(|c| c.node.leaves(out)),
            Node::Scroll(s) => s.content.leaves(out),
        }
    }

    /// The scroll container in the tree, if any.
    pub fn scroll(&self) -> Option<&Scroll> {
        match self {
            Node::Leaf { .. } => None,
            Node::Grid(g) => g.children.iter().find_map(|c| c.node.scroll()),
            Node::Scroll(s) => Some(s),
        }
    }
}

/// `FrameLayout.alignInDimension`.
pub fn align_in(pos: i32, length: i32, widget: i32, align: f32) -> i32 {
    pos + lerp(align, 0.0, (length - widget) as f32) as i32
}

/// `FrameLayout` with one child, of at least `min` size, at `(x, y)`: where the child
/// goes and how large the frame is.
pub fn frame(
    node: &mut Node,
    min: [i32; 2],
    at: [i32; 2],
    cell: Cell,
    places: &mut [[i32; 2]],
) -> [i32; 2] {
    node.arrange(places);
    let w = min[0].max(node.width() + cell.pad[0] + cell.pad[2]);
    let h = min[1].max(node.height() + cell.pad[1] + cell.pad[3]);
    node.set_x(at[0] + cell.x(w, node.width()), places);
    node.set_y(at[1] + cell.y(h, node.height()), places);
    [w, h]
}

/// `HeaderAndFooterLayout.arrangeElements` on a screen `size`: the header from the top,
/// the footer at the bottom, the contents 30 under the header if they fit, else as low
/// as they can be. The contents' place.
pub fn header_and_footer(
    size: [i32; 2],
    header_height: i32,
    footer_height: i32,
    header: Option<&mut Node>,
    contents: Option<&mut Node>,
    footer: Option<&mut Node>,
    places: &mut [[i32; 2]],
) -> [i32; 2] {
    let [w, h] = size;
    if let Some(n) = header {
        frame(n, [w, header_height], [0, 0], Cell::CENTRE, places);
    }
    if let Some(n) = footer {
        frame(
            n,
            [w, footer_height],
            [0, h - footer_height],
            Cell::CENTRE,
            places,
        );
    }
    let Some(n) = contents else {
        return [0, 0];
    };
    let [_, ch] = frame(n, [w, 0], [0, 0], Cell::CENTRE, places);
    let y = (header_height + 30).min(h - footer_height - ch);
    let x = n.x(places);
    n.set_y(y + (n.y(places)), places);
    [x, y]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The golden tool's case `c`, laid out here: the line vanilla's layouts printed.
    fn golden_case(c: u64) -> String {
        let mut state = (c * 7919 + 17) as i64;
        let mut next = |n: i64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state as u64) >> 33) as i64 % n
        };
        let mut boxes: Vec<(i32, i32)> = Vec::new();
        let leaf = |w: i64, h: i64, boxes: &mut Vec<(i32, i32)>| {
            boxes.push((w as i32, h as i32));
            Node::Leaf {
                id: boxes.len() - 1,
                w: w as i32,
                h: h as i32,
            }
        };
        let (w, h) = (200 + next(800) as i32, 120 + next(500) as i32);
        let mut header = Grid::horizontal(10);
        let title_w = 1 + next(300);
        header.push_column(leaf(title_w, 9, &mut boxes), Cell::CENTRE);
        header.push_column(leaf(20, 20, &mut boxes), Cell::CENTRE);
        let mut body = Grid::vertical(10);
        let column = Cell::align(0.5, 0.0);
        let parts = next(6);
        for _ in 0..parts {
            match next(3) {
                0 => {
                    let (bw, bh) = (1 + next(400), 8 + 9 * next(6));
                    body.push_row(leaf(bw, bh, &mut boxes), column);
                }
                1 => {
                    let mut row = Grid::horizontal(2);
                    let (aw, ah) = (1 + next(64), 1 + next(64));
                    row.push_column(leaf(aw, ah, &mut boxes), Cell::align(0.0, 0.5));
                    let (bw, bh) = (1 + next(200), 8 + 9 * next(4));
                    row.push_column(leaf(bw, bh, &mut boxes), Cell::align(0.0, 0.5));
                    body.push_row(Node::Grid(row), column);
                }
                _ => {
                    let mut lab = Grid::vertical(4);
                    let lw = 1 + next(200);
                    lab.push_row(leaf(lw, 9, &mut boxes), Cell::LEFT_TOP);
                    let (ew, eh) = (1 + next(300), 20 + next(60));
                    lab.push_row(leaf(ew, eh, &mut boxes), Cell::LEFT_TOP);
                    body.push_row(Node::Grid(lab), column);
                }
            }
        }
        let (list, columns) = (next(9) as usize, 1 + next(3) as usize);
        if list > 0 {
            let centred = Cell::align(0.5, 0.0);
            let mut grid = Grid {
                row_spacing: 2,
                column_spacing: 2,
                ..Grid::default()
            };
            let full = list / columns * columns;
            let mut last = Grid::horizontal(2);
            for i in 0..list {
                let bw = 1 + next(310);
                let b = leaf(bw, 20, &mut boxes);
                if i < full {
                    grid.add(b, i / columns, i % columns, 1, 1, centred);
                } else {
                    last.push_column(b, centred);
                }
            }
            if full != list {
                grid.add(Node::Grid(last), full / columns, 0, 1, columns, centred);
            }
            body.push_row(Node::Grid(grid), column);
        }
        let (mut footer, mut footer_height) = (None, 33);
        match next(3) {
            0 => {
                let mut f = Grid::horizontal(8);
                for _ in 0..1 + next(2) {
                    let bw = 1 + next(300);
                    f.push_column(leaf(bw, 20, &mut boxes), Cell::LEFT_TOP);
                }
                footer = Some(Node::Grid(f));
            }
            1 => {
                let bw = 1 + next(300);
                footer = Some(leaf(bw, 20, &mut boxes));
            }
            _ => footer_height = 5,
        }
        let mut places = vec![[0; 2]; boxes.len()];
        let mut header = Node::Grid(header);
        let mut contents = Node::Scroll(Box::new(Scroll {
            content: Node::Grid(body),
            max_height: h - 33 - footer_height,
            reserve: 10,
            x: 0,
            y: 0,
            h: 0,
        }));
        header_and_footer(
            [w, h],
            33,
            footer_height,
            Some(&mut header),
            Some(&mut contents),
            footer.as_mut(),
            &mut places,
        );
        let s = contents.scroll().unwrap();
        let mut line = format!(
            "{c} {w} {h} scroll {} {} {} {} boxes",
            s.x,
            s.y,
            s.content.width() + 2 * s.reserve,
            s.h
        );
        for p in places {
            line.push_str(&format!(" {},{}", p[0], p[1]));
        }
        line
    }

    #[test]
    fn dialog_trees_are_laid_out_as_vanillas_own_layouts_lay_them_out() {
        for (c, want) in super::super::layout_golden::CASES.iter().enumerate() {
            assert_eq!(golden_case(c as u64), *want, "case {c}");
        }
    }

    fn leaf(id: usize, w: i32, h: i32) -> Node {
        Node::Leaf { id, w, h }
    }

    #[test]
    fn a_vertical_layout_centres_its_children_in_its_column() {
        let mut places = vec![[0; 2]; 3];
        let mut g = Grid::vertical(10);
        g.push_row(leaf(0, 100, 20), Cell::align(0.5, 0.0));
        g.push_row(leaf(1, 51, 9), Cell::align(0.5, 0.0));
        g.push_row(leaf(2, 30, 20), Cell::LEFT_TOP);
        let mut n = Node::Grid(g);
        n.arrange(&mut places);
        assert_eq!((n.width(), n.height()), (100, 20 + 10 + 9 + 10 + 20));
        // (100 - 51) / 2 = 24.5, truncated.
        assert_eq!(places, [[0, 0], [24, 30], [0, 49]]);
        n.set_x(7, &mut places);
        n.set_y(3, &mut places);
        assert_eq!(places, [[7, 3], [31, 33], [7, 52]]);
    }

    #[test]
    fn rows_round_half_up_and_spans_divide_their_room() {
        let mut places = vec![[0; 2]; 4];
        let mut g = Grid::horizontal(2);
        g.push_column(leaf(0, 20, 20), Cell::align(0.5, 0.5));
        g.push_column(leaf(1, 40, 9), Cell::align(0.5, 0.5));
        let mut n = Node::Grid(g);
        n.arrange(&mut places);
        // (20 - 9) / 2 = 5.5: Math.round gives 6.
        assert_eq!(places[..2], [[0, 0], [22, 6]]);
        // A child over two columns: its width less the spacing between them, divided.
        let mut g = Grid {
            column_spacing: 2,
            ..Grid::default()
        };
        g.add(leaf(2, 31, 5), 0, 0, 1, 2, Cell::LEFT_TOP);
        g.add(leaf(3, 10, 5), 1, 0, 1, 1, Cell::LEFT_TOP);
        let mut n = Node::Grid(g);
        n.arrange(&mut places);
        // 29 in two: 14, then 15 once the remainders make a whole.
        assert_eq!((n.width(), n.height()), (14 + 2 + 15, 10));
        assert_eq!(divide(29, 2), [14, 15]);
        assert_eq!(divide(10, 3), [3, 3, 4]);
        assert_eq!(divide(-3, 2), [-1, -1]);
    }

    #[test]
    fn header_contents_and_footer_stand_as_vanillas() {
        let mut places = vec![[0; 2]; 3];
        let mut header = leaf(0, 50, 20);
        let mut contents = leaf(1, 200, 100);
        let mut footer = leaf(2, 150, 20);
        let at = header_and_footer(
            [400, 300],
            33,
            33,
            Some(&mut header),
            Some(&mut contents),
            Some(&mut footer),
            &mut places,
        );
        // The header's middle in its 33: round(6.5) = 7.
        assert_eq!(places[0], [175, 7]);
        assert_eq!(places[2], [125, 300 - 33 + 7]);
        assert_eq!(at, [100, 63]);
        assert_eq!(places[1], [100, 63]);
        // Too high for 30 under the header: as low as the footer allows.
        let mut contents = leaf(1, 200, 220);
        header_and_footer(
            [400, 300],
            33,
            33,
            None,
            Some(&mut contents),
            None,
            &mut places,
        );
        assert_eq!(places[1], [100, 300 - 33 - 220]);
    }
}
