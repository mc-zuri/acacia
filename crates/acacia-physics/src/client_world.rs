//! The world as the vanilla client collides with it (`Rules::Client`): the collision boxes only it gives a block
//! ([`BlockPhysics::client_floor`]) added to the view's.

use crate::aabb::Aabb;
use crate::math::{BlockPos, block_pos};
use crate::world::{BlockPhysics, WorldView};

pub(crate) struct ClientShapes<'a, W: ?Sized>(pub &'a W);

impl<W: WorldView + ?Sized> WorldView for ClientShapes<'_, W> {
    fn block_collisions(&self, pos: BlockPos, out: &mut Vec<Aabb>) {
        self.0.block_collisions(pos, out);
        if let Some(height) = self.0.block(pos).client_floor {
            out.push(Aabb::new(0.0, 0.0, 0.0, 1.0, height, 1.0));
        }
    }

    fn block(&self, pos: BlockPos) -> BlockPhysics {
        self.0.block(pos)
    }

    fn collisions(&self, area: &Aabb, out: &mut Vec<Aabb>) {
        self.0.collisions(area, out);
        let (min, max) = (block_pos(area.min), block_pos(area.max));
        for x in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for z in min[2]..=max[2] {
                    let Some(height) = self.0.block([x, y, z]).client_floor else { continue };
                    let (fx, fy, fz) = (x as f32, y as f32, z as f32);
                    let slab = Aabb::new(fx, fy, fz, fx + 1.0, fy + height, fz + 1.0);
                    if slab.intersects(area) {
                        out.push(slab);
                    }
                }
            }
        }
    }

    fn is_area_loaded(&self, area: &Aabb) -> bool {
        self.0.is_area_loaded(area)
    }
}
