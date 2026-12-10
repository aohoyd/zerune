module.exports.register = (ctx) => {
    const comments = ctx.GetService("Comments");
    ctx.AddMcpTool({
        name: "add_review_comment",
        description:
            "Record one finding for the review reference supplied with an explicit review request. A local session accepts general, file and line findings anywhere in the repository. A hosted snapshot accepts general or in-hunk inline findings.",
        inputSchema: {
            type: "object",
            properties: {
                review: { type: "string", description: "Exact review reference supplied with this turn." },
                severity: { type: "string", enum: ["info", "warning", "critical"] },
                body: { type: "string", minLength: 1 },
                placement: {
                    type: "object",
                    properties: {
                        kind: { type: "string", enum: ["general", "file", "inline"] },
                        path: {
                            type: "string",
                            description: "Repository-relative file path for file and inline findings.",
                        },
                        side: { type: "string", enum: ["old", "new"] },
                        startLine: { type: "integer", minimum: 1 },
                        excerpt: { type: "string", description: "Exact source lines for a local finding outside the displayed patch." },
                        endLine: { type: "integer", minimum: 1, description: "Inclusive; defaults to startLine." },
                    },
                    required: ["kind"],
                    additionalProperties: false,
                },
            },
            required: ["review", "severity", "body", "placement"],
            additionalProperties: false,
        },
        call: async (args, context) => ({
            id: await comments.ReviewAddAsync(context.sessionId, args.review, args.body, args.placement, args.severity),
        }),
    });
};
