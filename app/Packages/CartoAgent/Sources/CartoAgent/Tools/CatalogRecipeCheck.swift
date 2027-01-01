// Better Cartography — proprietary, see app/LICENSE.
import Foundation

/// A user can copy this request from Catalog. No layer names, source URLs
/// or other document text become instructions to the local Assistant.
public struct CatalogRecipeCheck: Equatable, Sendable {
    let recipeID: String
    let planID: String
    let jobID: String

    public init?(recipeID: String, planID: String, jobID: String) {
        guard ["hiking", "urban-context", "regional-editorial", "world-reference", "tetons"].contains(recipeID),
              planID.utf8.count == 64, planID.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
              UUID(uuidString: jobID)?.uuidString.lowercased() == jobID else { return nil }
        self.recipeID = recipeID
        self.planID = planID
        self.jobID = jobID
    }

    public var prompt: String {
        """
        Verify the \(recipeID) basemap. Check the current layers, gaps and offline readiness.
        recipe_id \(recipeID)
        recipe_plan_id \(planID)
        job_id \(jobID)
        """
    }

    init?(prompt: String) {
        let text = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let lines = text.split(whereSeparator: \.isNewline)
        guard lines.count == 4 else { return nil }
        self.init(recipeID: String(lines[1].dropFirst("recipe_id ".count)),
                  planID: String(lines[2].dropFirst("recipe_plan_id ".count)),
                  jobID: String(lines[3].dropFirst("job_id ".count)))
        guard self.prompt == text else { return nil }
    }
}
