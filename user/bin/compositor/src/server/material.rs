//! `mikros_material_v1` (MIKSPEC-0076.R32): the areas of a surface under
//! which the compositor draws a material (MIKSPEC-0066.R47). Each
//! `set_region` replaces the area of its material in the surface's pending
//! state and cuts it out of the areas of the other materials; the next commit
//! applies them. `set_frost`, `set_progressive` and `set_radius` give the
//! values of the materials. A surface has one material object at a time, and
//! the errors are those of MIKSPEC-0076.R31.

use super::area::Area;
use super::{ProtocolError, Rect, Request, Resource, Server, SurfaceId};
use crate::wayland::protocols::{
    mikros_material_v1, mikros_surface_material_v1, wl_region, wl_surface,
};
use crate::wayland::wire::Arg;

const NONE: u32 = 0;
const HAZE: u32 = 1;
const BLUR: u32 = 2;
const FROST: u32 = 3;
const PROGRESSIVE: u32 = 4;

/// The largest radius of the corners of a region, in logical pixels.
const RADIUS_MAX: u32 = 256;

/// The region of one material, in surface coordinates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    /// The rectangles that `set_region` added, whose corners the radius
    /// rounds, before the areas of the other materials were cut out.
    pub shape: Vec<Rect>,
    /// What remains of it after the cut-out.
    pub area: Area,
    /// The radius of the rounded corners of the shape, in logical pixels.
    pub radius: u32,
}

/// The blur of a region of `frost`: its radius and its tint as ARGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frost {
    pub radius: u32,
    pub tint: u32,
}

/// The blur of a region of `progressive`: the radius at its start and at
/// its end, and the direction, 1 for top to bottom and 2 for bottom to top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progressive {
    pub from: u32,
    pub to: u32,
    pub direction: u32,
}

/// The regions of a surface's materials.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Materials {
    pub haze: Region,
    pub blur: Region,
    pub frost: Region,
    pub progressive: Region,
    pub frost_values: Option<Frost>,
    pub progressive_values: Option<Progressive>,
}

impl Materials {
    /// The region of `material`, which is 1 to 4.
    fn region_mut(&mut self, material: u32) -> &mut Region {
        match material {
            HAZE => &mut self.haze,
            BLUR => &mut self.blur,
            FROST => &mut self.frost,
            _ => &mut self.progressive,
        }
    }
}

/// A rectangle of a region of a material that the compositor draws, with
/// the rounded corners that the shapes of its region give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rounded {
    pub rect: Rect,
    /// The radius of the shapes' corners, 0 for none.
    pub radius: u32,
    /// The rectangles whose rounded corners bound the rectangle.
    pub shapes: Vec<Rect>,
}

impl Rounded {
    /// A rectangle with square corners.
    pub fn plain(rect: Rect) -> Rounded {
        Rounded {
            rect,
            radius: 0,
            shapes: Vec::new(),
        }
    }
}

impl Region {
    /// The rectangles of the area, each with the corners of the shape.
    fn rounded(&self) -> impl Iterator<Item = Rounded> + '_ {
        self.area.rects().iter().map(|&rect| Rounded {
            rect,
            radius: self.radius,
            shapes: if self.radius == 0 {
                Vec::new()
            } else {
                self.shape.clone()
            },
        })
    }
}

impl Materials {
    /// The rectangles under which the compositor draws `haze`, on the CPU
    /// driver: the regions of `haze` and of `frost`, which it draws as haze
    /// (MIKSPEC-0066.R47). A region of `frost` without its values counts as
    /// one of `blur`.
    pub fn haze_rects(&self) -> Vec<Rounded> {
        let mut rects: Vec<Rounded> = self.haze.rounded().collect();
        if self.frost_values.is_some() {
            rects.extend(self.frost.rounded());
        }
        rects
    }

    /// The rectangles under which the compositor draws `blur`: the regions
    /// of `blur`, and those of `frost` and `progressive` without their
    /// values (MIKSPEC-0076.R32). A region of `progressive` with its values
    /// is drawn as nothing on the CPU driver.
    pub fn blur_rects(&self) -> Vec<Rounded> {
        let mut rects: Vec<Rounded> = self.blur.rounded().collect();
        if self.frost_values.is_none() {
            rects.extend(self.frost.rounded());
        }
        if self.progressive_values.is_none() {
            rects.extend(self.progressive.rounded());
        }
        rects
    }
}

impl Server {
    pub(super) fn material_request(
        &mut self,
        request: Request,
        resource: Resource,
        args: Vec<Arg>,
    ) -> Result<(), ProtocolError> {
        let invalid = |e| ProtocolError::invalid_method(request.object, format!("{e:?}"));

        match resource {
            Resource::Materials => {
                let mikros_material_v1::Request::GetMaterial { id, surface } =
                    mikros_material_v1::Request::decode(request.opcode, args).map_err(invalid)?;
                let c = self.client_mut(request);
                let Resource::Surface(surface) =
                    c.resource(request.object, surface, &wl_surface::INTERFACE)?
                else {
                    unreachable!("surfaces are wl_surface objects");
                };

                if self.surface_mut(surface)?.material.is_some() {
                    return Err(ProtocolError::new(
                        request.object,
                        mikros_material_v1::error::SURFACE_EXISTS,
                        "a second material object of a surface",
                    ));
                }

                let interface = &mikros_surface_material_v1::INTERFACE;
                let c = self.client_mut(request);
                c.create(id, interface, request.version, Resource::Material(surface))?;
                self.surface_mut(surface)?.material = Some(id.0);
                Ok(())
            }

            Resource::Material(surface) => {
                match mikros_surface_material_v1::Request::decode(request.opcode, args)
                    .map_err(invalid)?
                {
                    mikros_surface_material_v1::Request::SetRegion { material, region } => {
                        self.set_material(request, surface, material, region)
                    }

                    mikros_surface_material_v1::Request::SetFrost { radius, tint } => {
                        self.pending_materials(request, surface)?.frost_values =
                            Some(Frost { radius, tint });
                        Ok(())
                    }

                    mikros_surface_material_v1::Request::SetProgressive {
                        radius_from,
                        radius_to,
                        direction,
                    } => {
                        self.pending_materials(request, surface)?.progressive_values =
                            Some(Progressive {
                                from: radius_from,
                                to: radius_to,
                                direction,
                            });
                        Ok(())
                    }

                    mikros_surface_material_v1::Request::SetRadius { material, radius } => {
                        if !(HAZE..=PROGRESSIVE).contains(&material) {
                            let code = mikros_surface_material_v1::error::INVALID_MATERIAL;
                            return Err(ProtocolError::new(
                                request.object,
                                code,
                                "a radius of a material that is none or unknown",
                            ));
                        }
                        let materials = self.pending_materials(request, surface)?;
                        materials.region_mut(material).radius = radius.min(RADIUS_MAX);
                        Ok(())
                    }

                    mikros_surface_material_v1::Request::Destroy => {
                        if let Some(s) = self.surfaces.get_mut(&surface)
                            && s.material == Some(request.object)
                        {
                            s.material = None;
                        }
                        self.client_mut(request).destroy(request.object);
                        Ok(())
                    }
                }
            }

            _ => unreachable!("material_request handles materials"),
        }
    }

    /// The materials of the pending state of `surface`, or the error of a
    /// request after the surface is gone.
    fn pending_materials(
        &mut self,
        request: Request,
        surface: SurfaceId,
    ) -> Result<&mut Materials, ProtocolError> {
        match self.surfaces.get_mut(&surface) {
            Some(surface) => Ok(&mut surface.pending.materials),
            None => {
                let code = mikros_surface_material_v1::error::NO_SURFACE;
                let message = "a request of a material whose surface is gone";
                Err(ProtocolError::new(request.object, code, message))
            }
        }
    }

    fn set_material(
        &mut self,
        request: Request,
        surface: SurfaceId,
        material: u32,
        region: u32,
    ) -> Result<(), ProtocolError> {
        let error = |code, message: &str| ProtocolError::new(request.object, code, message);

        if material > PROGRESSIVE {
            let code = mikros_surface_material_v1::error::INVALID_MATERIAL;
            return Err(error(code, "a material from none to progressive"));
        }
        self.client_mut(request)
            .resource(request.object, region, &wl_region::INTERFACE)?;
        let rects = self.regions.get(&(request.client, region));

        let rects = rects.map(Vec::as_slice).unwrap_or_default();
        let area = Area::of(rects);
        let added: Vec<Rect> = rects.iter().filter(|r| r.0).map(|r| r.1).collect();
        let Some(surface) = self.surfaces.get_mut(&surface) else {
            let code = mikros_surface_material_v1::error::NO_SURFACE;
            return Err(error(code, "a request of a material whose surface is gone"));
        };
        let materials = &mut surface.pending.materials;
        for other in [HAZE, BLUR, FROST, PROGRESSIVE] {
            materials.region_mut(other).area.cut(&area);
        }

        if material != NONE {
            let region = materials.region_mut(material);
            region.shape = added;
            region.area = area;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Server;
    use super::super::tests::TestClient;
    use super::*;
    use crate::wayland::protocols::wl_compositor;
    use crate::wayland::wire::NewId;

    /// The client's registry is 2, its compositor 3 and its material
    /// global 4, with a surface 5 and its material object 6.
    fn surface(server: &mut Server) -> TestClient {
        let client = TestClient::new(server);
        client.send(server, 1, 1, vec![Arg::NewId(NewId(2))]);
        client.bind(server, 2, &wl_compositor::INTERFACE, 3);
        client.bind(server, 2, &mikros_material_v1::INTERFACE, 4);
        client.send(server, 3, 0, vec![Arg::NewId(NewId(5))]);

        client.send(
            server,
            4,
            0,
            vec![Arg::NewId(NewId(6)), Arg::Object(Some(5))],
        );
        client
    }

    /// Makes the region `id` of `rect` and sets it as `material`.
    fn set(server: &mut Server, client: &TestClient, id: u32, material: u32, rect: [i32; 4]) {
        client.send(server, 3, 1, vec![Arg::NewId(NewId(id))]);
        client.send(server, id, 1, Vec::from(rect.map(Arg::Int)));
        client.send(
            server,
            6,
            0,
            vec![Arg::Uint(material), Arg::Object(Some(id))],
        );
    }

    fn materials(server: &Server) -> (&Materials, &Materials) {
        let (_, surface) = server.surfaces().next().unwrap();
        (&surface.pending.materials, &surface.current.materials)
    }

    #[test]
    fn applies_the_areas_of_materials_with_the_next_commit() {
        let mut server = Server::new();
        let client = surface(&mut server);
        set(&mut server, &client, 7, HAZE, [0, 0, 100, 40]);
        assert_eq!(client.error(&mut server), None);
        let (pending, current) = materials(&server);

        assert!(pending.haze.area.contains(99, 39));
        assert!(current.haze.area.is_empty());
        client.send(&mut server, 5, 6, vec![]);
        let (_, current) = materials(&server);
        assert!(current.haze.area.contains(99, 39));
        assert!(!current.haze.area.contains(100, 0));
    }

    #[test]
    fn cuts_each_area_out_of_the_other_material() {
        let mut server = Server::new();
        let client = surface(&mut server);
        set(&mut server, &client, 7, HAZE, [0, 0, 100, 40]);
        set(&mut server, &client, 8, BLUR, [0, 0, 50, 40]);
        set(&mut server, &client, 9, NONE, [90, 0, 10, 40]);
        let (pending, _) = materials(&server);
        assert!(pending.blur.area.contains(10, 10));
        assert!(!pending.haze.area.contains(10, 10));

        assert!(pending.haze.area.contains(60, 10));
        assert!(!pending.haze.area.contains(95, 10));
        let rect = Rect {
            x: 50,
            y: 0,
            width: 40,
            height: 40,
        };
        assert_eq!(pending.haze.area.rects(), [rect]);
    }

    #[test]
    fn refuses_unknown_materials() {
        let mut server = Server::new();
        let client = surface(&mut server);
        set(&mut server, &client, 7, 5, [0, 0, 10, 10]);
        let invalid = mikros_surface_material_v1::error::INVALID_MATERIAL;
        assert_eq!(client.error(&mut server), Some(invalid));
    }

    #[test]
    fn gives_a_surface_one_material_object_at_a_time() {
        let mut server = Server::new();
        let client = surface(&mut server);
        let again = || vec![Arg::NewId(NewId(7)), Arg::Object(Some(5))];
        client.send(&mut server, 4, 0, again());
        let exists = mikros_material_v1::error::SURFACE_EXISTS;

        assert_eq!(client.error(&mut server), Some(exists));
        // Once the first is destroyed, the surface may get another.
        let mut server = Server::new();
        let client = surface(&mut server);
        client.send(&mut server, 6, 1, vec![]);
        client.send(&mut server, 4, 0, again());
        assert_eq!(client.error(&mut server), None);
    }

    #[test]
    fn refuses_requests_after_the_surface_but_destroy() {
        let mut server = Server::new();
        let client = surface(&mut server);
        client.send(&mut server, 5, 0, vec![]);
        set(&mut server, &client, 7, HAZE, [0, 0, 10, 10]);
        let no_surface = mikros_surface_material_v1::error::NO_SURFACE;

        assert_eq!(client.error(&mut server), Some(no_surface));
        let client = surface(&mut server);
        client.send(&mut server, 5, 0, vec![]);
        client.send(&mut server, 6, 1, vec![]);
        assert_eq!(client.error(&mut server), None);
    }

    /// Sends the request `opcode` of the material object 6.
    fn material(server: &mut Server, client: &TestClient, opcode: u16, args: Vec<u32>) {
        client.send(server, 6, opcode, args.into_iter().map(Arg::Uint).collect());
    }

    fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn takes_regions_of_frost_and_progressive_and_cuts_them_out_of_each_other() {
        let mut server = Server::new();
        let client = surface(&mut server);
        set(&mut server, &client, 7, HAZE, [0, 0, 100, 40]);
        set(&mut server, &client, 8, FROST, [0, 0, 50, 40]);
        set(&mut server, &client, 9, PROGRESSIVE, [0, 0, 20, 40]);
        assert_eq!(client.error(&mut server), None);

        let (pending, _) = materials(&server);
        assert_eq!(pending.progressive.area.rects(), [rect(0, 0, 20, 40)]);
        assert!(pending.frost.area.contains(30, 10) && !pending.frost.area.contains(10, 10));
        assert!(pending.haze.area.contains(60, 10) && !pending.haze.area.contains(30, 10));
        // The shape of a region stays whole after the others were cut out.
        assert_eq!(pending.haze.shape, [rect(0, 0, 100, 40)]);
        assert_eq!(pending.frost.shape, [rect(0, 0, 50, 40)]);
    }

    #[test]
    fn treats_frost_and_progressive_without_values_as_blur_and_with_them_as_the_cpu_driver_does() {
        let mut server = Server::new();
        let client = surface(&mut server);
        set(&mut server, &client, 7, FROST, [0, 0, 10, 10]);
        set(&mut server, &client, 8, PROGRESSIVE, [20, 0, 10, 10]);
        let (pending, _) = materials(&server);
        assert!(pending.haze_rects().is_empty());
        assert_eq!(
            pending.blur_rects(),
            [rect(0, 0, 10, 10), rect(20, 0, 10, 10)].map(Rounded::plain)
        );

        // The values of frost and progressive: frost is drawn as haze,
        // progressive as nothing.
        material(&mut server, &client, 2, vec![8, 0xff00_ff00]);
        material(&mut server, &client, 3, vec![0, 16, 1]);
        assert_eq!(client.error(&mut server), None);
        let (pending, _) = materials(&server);
        assert_eq!(
            pending.frost_values,
            Some(Frost {
                radius: 8,
                tint: 0xff00_ff00
            })
        );
        assert_eq!(
            pending.progressive_values,
            Some(Progressive {
                from: 0,
                to: 16,
                direction: 1
            })
        );
        assert_eq!(pending.haze_rects(), [Rounded::plain(rect(0, 0, 10, 10))]);
        assert!(pending.blur_rects().is_empty());
    }

    #[test]
    fn keeps_the_radius_of_a_material_through_a_new_region_and_limits_it() {
        let mut server = Server::new();
        let client = surface(&mut server);
        material(&mut server, &client, 4, vec![HAZE, 12]);
        material(&mut server, &client, 4, vec![PROGRESSIVE, 1000]);
        set(&mut server, &client, 7, HAZE, [0, 0, 40, 40]);
        let (pending, _) = materials(&server);
        assert_eq!(
            (pending.haze.radius, pending.progressive.radius),
            (12, RADIUS_MAX)
        );
        assert_eq!((pending.blur.radius, pending.frost.radius), (0, 0));
        // It applies with the next commit.
        assert_eq!(materials(&server).1.haze.radius, 0);
        client.send(&mut server, 5, 6, vec![]);
        assert_eq!(materials(&server).1.haze.radius, 12);
    }

    #[test]
    fn refuses_a_radius_of_no_material_or_an_unknown_one() {
        for material_id in [NONE, 5] {
            let mut server = Server::new();
            let client = surface(&mut server);
            material(&mut server, &client, 4, vec![material_id, 8]);
            let invalid = mikros_surface_material_v1::error::INVALID_MATERIAL;
            assert_eq!(client.error(&mut server), Some(invalid), "{material_id}");
        }
    }

    #[test]
    fn refuses_the_new_requests_after_the_surface_is_gone() {
        for args in [(2, vec![1, 0]), (3, vec![1, 2, 1]), (4, vec![HAZE, 4])] {
            let mut server = Server::new();
            let client = surface(&mut server);
            client.send(&mut server, 5, 0, vec![]);
            material(&mut server, &client, args.0, args.1);
            let no_surface = mikros_surface_material_v1::error::NO_SURFACE;
            assert_eq!(client.error(&mut server), Some(no_surface));
        }
    }

    #[test]
    fn gives_each_rectangle_of_a_region_the_corners_of_its_shapes() {
        let mut server = Server::new();
        let client = surface(&mut server);
        material(&mut server, &client, 4, vec![HAZE, 12]);
        set(&mut server, &client, 7, HAZE, [0, 0, 100, 40]);
        // A material with no radius has square corners, with no shapes sent.
        set(&mut server, &client, 8, BLUR, [10, 10, 20, 20]);
        let (pending, _) = materials(&server);

        let haze = pending.haze_rects();
        // The blur is cut out of the haze, which leaves four rectangles.
        assert_eq!(haze.len(), 4, "{haze:?}");
        assert!(haze.iter().all(|r| r.radius == 12));
        assert!(haze.iter().all(|r| r.shapes == [rect(0, 0, 100, 40)]));
        assert_eq!(pending.blur_rects(), [Rounded::plain(rect(10, 10, 20, 20))]);
    }
}
