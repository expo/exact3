use crate::property::{Kind, Property, Size};
use exact_layout::{
    AlignSelf, BoxSizing, BoxStyle, Display, GridAlignment, LayoutSides, LayoutUnit, LeafMetrics,
    LeafSizing, Overflow, Position, TextAlign, TextStyle, UnicodeBidi, VerticalAlign,
};
use std::{fmt::Write, num::NonZeroU16};

pub const VIEWPORT: [u16; 2] = [800, 600];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Element {
    #[default]
    Div,
    Span,
    Button,
    Image([NonZeroU16; 2]),
    #[cfg(test)]
    Svg(Option<[u16; 2]>),
    #[cfg(test)]
    EmptyImage,
}

impl Element {
    pub fn image(width: u16, height: u16) -> Self {
        Self::Image(
            [width, height].map(|n| NonZeroU16::new(n).expect("image dimensions are positive")),
        )
    }

    pub fn pixels(self) -> Option<[u16; 2]> {
        match self {
            Self::Image(size) => Some(size.map(NonZeroU16::get)),
            _ => None,
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Div => "div",
            Self::Span => "span",
            Self::Button => "button",
            Self::Image(_) => "img",
            #[cfg(test)]
            Self::Svg(_) => "svg",
            #[cfg(test)]
            Self::EmptyImage => "img",
        }
    }

    fn display(self) -> Display {
        match self {
            Self::Div => Display::Block,
            Self::Button => Display::InlineBlock,
            Self::Span | Self::Image(_) => Display::Inline,
            #[cfg(test)]
            Self::Svg(_) | Self::EmptyImage => Display::Inline,
        }
    }

    pub fn is_replaced(self) -> bool {
        match self {
            Self::Image(_) => true,
            #[cfg(test)]
            Self::Svg(_) | Self::EmptyImage => true,
            _ => false,
        }
    }

    pub fn leaf_metrics(self) -> Option<LeafMetrics> {
        let fixed = |size: [u16; 2]| {
            LeafMetrics::fixed(size.map(|n| LayoutUnit::from_raw(i32::from(n) * 64)))
        };
        if let Some([w, h]) = self.pixels() {
            let mut answer = fixed([w, h]);
            answer.ratio = Some(f64::from(w) / f64::from(h));
            return Some(answer);
        }
        #[cfg(test)]
        if self == Self::EmptyImage {
            return Some(LeafMetrics {
                has_natural_size: false,
                ..fixed([0, 0])
            });
        }
        #[cfg(test)]
        if let Self::Svg(view_box) = self {
            let mut answer = fixed([300, 150]);
            answer.has_natural_size = false;
            answer.ratio = view_box.map(|[w, h]| f64::from(w) / f64::from(h));
            return Some(answer);
        }
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub(crate) reduction_id: usize,
    pub element: Element,
    pub properties: Vec<Property>,
    pub text: String,
    pub children: Vec<Node>,
}

impl Node {
    pub fn with(mut self, property: Property) -> Self {
        self.set(property);
        self
    }

    pub fn set(&mut self, property: Property) {
        match self
            .properties
            .binary_search_by_key(&property.kind(), Property::kind)
        {
            Ok(i) => self.properties[i] = property,
            Err(i) => self.properties.insert(i, property),
        }
    }

    pub fn get(&self, kind: Kind) -> Option<&Property> {
        self.properties
            .iter()
            .find(|property| property.kind() == kind)
    }

    /// Computed defaults from the element, followed by the declared rows. A
    /// flex or grid item, a float and an absolutely positioned box are
    /// blockified (CSS Display 3 §2.7), as the browser computes them.
    pub fn computed(
        &self,
        writing: exact_layout::Writing,
        inherited: &TextStyle,
        parent: Display,
    ) -> (BoxStyle, TextStyle) {
        let mut style = BoxStyle {
            display: self.element.display(),
            ..BoxStyle::default()
        };
        style.writing = writing;
        // `align-items` and `justify-items` compute to `normal` initially.
        style.grid_container.align_items = GridAlignment::Standard(AlignSelf::Normal);
        style.grid_container.justify_items = GridAlignment::Standard(AlignSelf::Normal);
        let mut text = inherited.clone();
        if self.element == Element::Button {
            style.box_sizing = BoxSizing::BorderBox;
            style.border = LayoutSides {
                top: LayoutUnit::from_raw(128),
                right: LayoutUnit::from_raw(128),
                bottom: LayoutUnit::from_raw(128),
                left: LayoutUnit::from_raw(128),
            };
            style.padding = [1., 6., 1., 6.].map(exact_layout::LengthValue::Px);
            text.text_align = TextAlign::Center;
        }
        // The user-agent style sheet gives a `div` `unicode-bidi: isolate`; the
        // property is not inherited.
        text.unicode_bidi = match self.element {
            Element::Div => UnicodeBidi::Isolate,
            Element::Span | Element::Button | Element::Image(_) => UnicodeBidi::Normal,
            #[cfg(test)]
            Element::Svg(_) | Element::EmptyImage => UnicodeBidi::Normal,
        };
        text.vertical_align = VerticalAlign::Baseline;
        if self.element.pixels().is_some() {
            // The user-agent style sheet clips a replaced element's overflow.
            style.overflow = [Overflow::Clip; 2];
        }
        #[cfg(test)]
        if matches!(self.element, Element::Svg(_)) {
            style.overflow = [Overflow::Hidden; 2];
        }
        for property in &self.properties {
            property.apply(&mut style, &mut text);
        }
        if self.element.is_replaced() {
            // The host's natural ratio applies only where no preferred ratio
            // is authored (CSS Sizing 4 §5: `aspect-ratio: w / h` replaces
            // the natural one), as the parity adapter posts it.
            style.leaf_sizing = LeafSizing::Replaced {
                ratio_from_host: self.get(Kind::AspectRatio).is_none(),
            };
        }
        let item = matches!(
            parent,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        let positioned = matches!(style.position, Position::Absolute | Position::Fixed);
        // The static position of a positioned box that was inline-level is
        // its place in a line (CSS 2.2 §10.3.7).
        style.hypothetical_inline = positioned
            && matches!(
                style.display,
                Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
            );
        if item || style.float != exact_layout::FloatSide::None || positioned {
            style.display = match style.display {
                Display::Inline | Display::InlineBlock => Display::Block,
                Display::InlineFlex => Display::Flex,
                Display::InlineGrid => Display::Grid,
                other => other,
            };
        }
        style.overflow = Overflow::computed_pair(style.overflow);
        (style, text)
    }

    pub fn display(&self) -> Display {
        match self.get(Kind::Display) {
            Some(Property::Display(display)) => *display,
            _ => self.element.display(),
        }
    }

    pub fn count(&self) -> usize {
        1 + self.children.iter().map(Self::count).sum::<usize>()
    }

    pub fn html(&self) -> String {
        let mut html = String::new();
        let mut index = Some(0);
        self.write_html(&mut html, &mut index, false);
        html
    }

    pub fn browser_html(&self) -> String {
        self.browser_html_as(false)
    }

    /// The page, with each percentage declaration written as `calc()` of
    /// itself when `percent_calc` is set.
    pub fn browser_html_as(&self, percent_calc: bool) -> String {
        let shell = viewport();
        let mut html = String::new();
        shell.open(&mut html, None, false);
        self.write_html(&mut html, &mut Some(0), percent_calc);
        html.push_str("</div>");
        html
    }

    fn open(&self, output: &mut String, index: Option<usize>, percent_calc: bool) {
        write!(output, "<{}", self.element.tag()).unwrap();
        if let Some(index) = index {
            write!(output, " data-box=\"{index}\"").unwrap();
        }
        if let Some([width, height]) = self.element.pixels() {
            write!(output, " data-natural=\"{width}x{height}\" src=\"data:image/svg+xml,%3Csvg%20xmlns=%27http://www.w3.org/2000/svg%27%20width=%27{width}%27%20height=%27{height}%27/%3E\"").unwrap();
        }
        #[cfg(test)]
        if self.element == Element::EmptyImage {
            output.push_str(" alt=\"\"");
        }
        #[cfg(test)]
        if let Element::Svg(Some([w, h])) = self.element {
            write!(output, " viewBox=\"0 0 {w} {h}\"").unwrap();
        }
        if !self.properties.is_empty() {
            output.push_str(" style=\"");
            for (i, property) in self.properties.iter().enumerate() {
                let (name, mut value) = property.declaration();
                if percent_calc && property.percentage().is_some() {
                    value = format!("calc({value})");
                }
                if i != 0 {
                    output.push(';');
                }
                write!(output, "{name}:{value}").unwrap();
            }
            output.push('"');
        }
        output.push('>');
    }

    fn write_html(&self, output: &mut String, index: &mut Option<usize>, percent_calc: bool) {
        self.open(output, *index, percent_calc);
        if let Some(index) = index {
            *index += 1;
        }
        if self.element.pixels().is_some() {
            assert!(
                self.text.is_empty() && self.children.is_empty(),
                "an image is a leaf"
            );
            return;
        }
        for ch in self.text.chars() {
            match ch {
                '&' => output.push_str("&amp;"),
                '<' => output.push_str("&lt;"),
                '\n' => output.push_str("&#10;"),
                '\t' => output.push_str("&#9;"),
                '>' => output.push_str("&gt;"),
                _ => output.push(ch),
            }
        }
        for child in &self.children {
            child.write_html(output, index, percent_calc);
        }
        write!(output, "</{}>", self.element.tag()).unwrap();
    }
}

pub fn viewport() -> Node {
    Node::default()
        .with(Property::Width(Size::Px(VIEWPORT[0])))
        .with(Property::Height(Size::Px(VIEWPORT[1])))
        .with(Property::Position(Position::Relative))
        .with(Property::Overflow(Overflow::Hidden))
}

#[cfg(test)]
pub fn control_document() -> Node {
    use crate::property::{Border, Extent, Length};
    let mut root = Node::default()
        .with(Property::Width(Size::Px(120)))
        .with(Property::MarginLeft(Length::Px(7)))
        .with(Property::Position(Position::Relative))
        .with(Property::Top(Length::Units(17)))
        .with(Property::BorderRight(Border(3)))
        .with(Property::BorderLeft(Border(2)))
        .with(Property::PaddingLeft(Extent::Px(4)))
        .with(Property::PaddingRight(Extent::Px(6)))
        .with(Property::Overflow(Overflow::Hidden));
    root.children.push(
        Node::default()
            .with(Property::Width(Size::Units(6465)))
            .with(Property::Height(Size::Px(13)))
            .with(Property::MarginTop(Length::Px(2))),
    );
    root.children
        .push(Node::default().with(Property::Display(Display::None)));
    root.children
        .push(Node::default().with(Property::Height(Size::Px(0))));
    root
}
