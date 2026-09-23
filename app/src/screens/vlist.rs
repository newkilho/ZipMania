//! 가상 목록, 스크롤 컨테이너 안의 spacer(전체 높이) + 보이는 만큼의 행 풀(절대 위치), 행 데이터는 호출측
//! 풀의 첫 행이 템플릿이고 행 높이는 창에 붙은 뒤 그 행에서 잰다 (D3.19)

use kilhoui::{Document, Element};

const OVERSCAN: usize = 4;

/// 목록 하나, body = 스크롤 컨테이너 id, spacer = 전체 높이 요소 id, pool = 행 풀 id
/// Copy = 상태의 빌림을 놓은 채 스크롤(scroll_to 는 scroll 이벤트를 그 자리에서 돌린다)
#[derive(Clone, Copy)]
pub struct VList {
    body: &'static str,
    spacer: &'static str,
    pool: &'static str,
    pub row_h: f32,
}

impl VList {
    pub const fn new(body: &'static str, spacer: &'static str, pool: &'static str) -> Self {
        Self { body, spacer, pool, row_h: 0.0 }
    }

    /// 행 높이(레이아웃이 있어야 잰다, 창에 붙기 전엔 0)
    fn measure(&mut self, doc: &Document<'_>) -> bool {
        if self.row_h > 0.0 {
            return true;
        }
        let Some(pool) = doc.get_element_by_id(self.pool) else { return false };
        let Some(first) = pool.children().find(|c| !c.is_text()) else { return false };
        let h = first.bounding_rect().h;
        if h <= 0.0 {
            return false;
        }
        self.row_h = h;
        true
    }

    /// 스크롤 위치로 풀을 옮기고 행을 다시 채운다, count = 전체 행 수, fill(행 요소, 인덱스)
    /// count 0 = spacer 숨김, 창에 붙기 전에는 아무것도 못 하고 false
    pub fn fill(&mut self, doc: &Document<'_>, count: usize, mut fill: impl FnMut(Element<'_>, usize)) -> bool {
        let (Some(body), Some(spacer), Some(pool)) =
            (doc.get_element_by_id(self.body), doc.get_element_by_id(self.spacer), doc.get_element_by_id(self.pool))
        else {
            return false;
        };
        if count == 0 {
            spacer.class_list().add("hidden");
            return true;
        }
        spacer.class_list().remove("hidden");
        if !self.measure(doc) {
            return false;
        }
        let row_h = self.row_h;
        let _ = spacer.set_attribute("style", &format!("height:{}px", count as f32 * row_h));
        let (_, y) = body.scroll_offset();
        let visible_h = body.bounding_rect().h;
        let first = ((y / row_h).floor() as usize).saturating_sub(OVERSCAN).min(count - 1);
        let need = ((visible_h / row_h).ceil() as usize + 1 + 2 * OVERSCAN).min(count - first).max(1);
        let _ = pool.set_attribute("style", &format!("top:{}px", first as f32 * row_h));

        let mut rows: Vec<Element> = pool.children().filter(|c| !c.is_text()).collect();
        while rows.len() < need {
            let Ok(r) = rows[0].clone_node() else { break };
            let _ = pool.append_child(r);
            rows.push(r);
        }
        for r in rows.drain(need.min(rows.len())..) {
            r.remove();
        }
        for (k, r) in rows.iter().enumerate() {
            let i = first + k;
            let _ = r.set_attribute("data-index", &i.to_string());
            fill(*r, i);
        }
        true
    }

    /// 한 화면 행 수(PageUp/Down 폭), 최소 1
    pub fn page_size(&self, doc: &Document<'_>) -> usize {
        if self.row_h <= 0.0 {
            return 1;
        }
        let h = doc.get_element_by_id(self.body).map(|b| b.bounding_rect().h).unwrap_or(0.0);
        ((h / self.row_h).floor() as usize).max(1)
    }

    /// 그 행이 보이도록 컨테이너 스크롤(위/아래 딱 맞게)
    pub fn ensure_visible(&self, doc: &Document<'_>, index: usize) {
        if self.row_h <= 0.0 {
            return;
        }
        let Some(body) = doc.get_element_by_id(self.body) else { return };
        let (x, y) = body.scroll_offset();
        let h = body.bounding_rect().h;
        let top = index as f32 * self.row_h;
        let bottom = top + self.row_h;
        if top < y {
            body.scroll_to(x, top);
        } else if bottom > y + h {
            body.scroll_to(x, bottom - h);
        }
    }

    /// 컨테이너 안 콘텐츠 y(스크롤 반영) → 행 인덱스
    pub fn index_at(&self, y: f32) -> Option<usize> {
        if self.row_h <= 0.0 || y < 0.0 {
            return None;
        }
        Some((y / self.row_h).floor() as usize)
    }
}

/// 이벤트 대상에서 data-index 가 붙은 조상까지 올라가 인덱스
pub fn row_index_of(target: Element<'_>) -> Option<usize> {
    let mut e = Some(target);
    while let Some(x) = e {
        if let Some(i) = x.attribute("data-index") {
            return i.parse().ok();
        }
        e = x.parent();
    }
    None
}
